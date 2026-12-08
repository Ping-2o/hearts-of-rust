//! Military Industrial Organizations (AAT) — `common/military_industrial_organization`.
//!
//! An MIO is an industrial design/production team attached to equipment
//! categories. It accumulates *funds*, sizes up, unlocks traits, and the
//! unlocked traits apply equipment / production / research bonuses.
//!
//! Constants are the shipped `NProduction` defines (`00_defines.lua`):
//! * `FUNDS_FOR_SIZE_UP = 700` (line 4467)
//! * `FUNDS_FOR_SIZE_UP_LEVEL_POW = 1.8` (line 4469)
//! * `UNLOCKED_TRAITS_PER_SIZE_UP = 1` (line 4470)
//! * `FUNDS_FOR_RESEARCH_COMPLETION_PER_RESEARCH_COST = 500` (line 4472)
//! * `FUNDS_FOR_CREATING_EQUIPMENT_VARIANT = 0` (line 4473)
//! * `FUNDS_FROM_MANUFACTURER_PER_IC_PER_DAY = 0.1` (line 4474)
//!
//! Binary evidence: the MIO classes are stripped from the Mach-O; the
//! `CEquipmentVariant` command surface that MIO-assigned design teams feed
//! is visible at 0x1010bda60 / 0x1010be110 (`hoi4.bndb`, Binary Ninja).

use crate::designers::txt_files;
use crate::{ro_text, text_doc, Error};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// `NProduction::FUNDS_FOR_SIZE_UP`.
pub const FUNDS_FOR_SIZE_UP: f32 = 700.0;
/// `NProduction::FUNDS_FOR_SIZE_UP_LEVEL_POW`.
pub const FUNDS_FOR_SIZE_UP_LEVEL_POW: f32 = 1.8;
/// `NProduction::UNLOCKED_TRAITS_PER_SIZE_UP`.
pub const UNLOCKED_TRAITS_PER_SIZE_UP: u32 = 1;
/// `NProduction::FUNDS_FOR_RESEARCH_COMPLETION_PER_RESEARCH_COST`.
pub const FUNDS_FOR_RESEARCH_COMPLETION_PER_RESEARCH_COST: f32 = 500.0;
/// `NProduction::FUNDS_FROM_MANUFACTURER_PER_IC_PER_DAY`.
pub const FUNDS_FROM_MANUFACTURER_PER_IC_PER_DAY: f32 = 0.1;

/// How an MIO trait is gated by its parents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ParentMode {
    /// `parent = { … }` or no parent block.
    #[default]
    Any,
    /// `any_parent = { … }` (at least one).
    AnyOf,
    /// `all_parents = { … }` (all).
    AllOf,
}

/// One MIO trait (including the initial trait, which has no token/position).
#[derive(Clone, Debug, Default)]
pub struct MioTrait {
    /// `token = …` (absent on `initial_trait`).
    pub token: Option<String>,
    pub name: String,
    pub icon: Option<String>,
    pub position: Option<(i32, i32)>,
    pub relative_position_id: Option<String>,
    pub parents: Vec<String>,
    pub parent_mode: ParentMode,
    /// Every `*_bonus = { … }` block, e.g. `equipment_bonus`,
    /// `production_bonus`, `research_bonus`, `country_bonus`.
    pub bonuses: BTreeMap<String, BTreeMap<String, f32>>,
}

impl MioTrait {
    /// The trait's identity: token when present, else its name.
    pub fn id(&self) -> &str {
        self.token.as_deref().unwrap_or(&self.name)
    }

    pub fn bonus(&self, kind: &str, stat: &str) -> f32 {
        self.bonuses.get(kind).and_then(|m| m.get(stat)).copied().unwrap_or(0.0)
    }
}

/// One MIO definition.
#[derive(Clone, Debug, Default)]
pub struct Mio {
    pub name: String,
    pub icon: Option<String>,
    /// `include = generic_tank_organization` (resolved after load).
    pub include: Option<String>,
    pub equipment_type: Vec<String>,
    pub research_categories: Vec<String>,
    pub initial_trait: Option<MioTrait>,
    pub traits: Vec<MioTrait>,
    /// `tree_header_text = { text = … x = … }`.
    pub tree_headers: Vec<String>,
}

impl Mio {
    pub fn trait_by_id(&self, id: &str) -> Option<&MioTrait> {
        self.initial_trait
            .iter()
            .chain(self.traits.iter())
            .find(|t| t.id() == id)
    }
}

/// All MIOs loaded from the game.
#[derive(Clone, Debug, Default)]
pub struct MioDb {
    pub orgs: BTreeMap<String, Mio>,
}

/// Load every MIO from `common/military_industrial_organization/organizations`.
pub fn load_mio_db(game_dir: &Path) -> Result<MioDb, Error> {
    let root = game_dir.join("common/military_industrial_organization/organizations");
    let mut db = MioDb::default();
    for file in txt_files(&root)? {
        let doc = text_doc(&file)?;
        for m in doc.members_ro(0) {
            let Some(name) = m.key else { continue };
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut mio = Mio { name: name.to_owned(), ..Default::default() };
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("include") {
                    mio.include = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("icon") {
                    mio.icon = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("equipment_type") && doc.is_container(f.idx) {
                    mio.equipment_type = read_name_list(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("research_categories") && doc.is_container(f.idx) {
                    mio.research_categories = read_name_list(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("initial_trait") {
                    if let Some(t) = parse_trait(&doc, f.idx) {
                        mio.initial_trait = Some(t);
                    }
                } else if k.eq_ignore_ascii_case("trait") {
                    if let Some(t) = parse_trait(&doc, f.idx) {
                        mio.traits.push(t);
                    }
                } else if k.eq_ignore_ascii_case("tree_header_text") && doc.is_container(f.idx) {
                    for e in doc.members_ro(f.idx) {
                        if e.key.map(|x| x.eq_ignore_ascii_case("text")).unwrap_or(false) {
                            if let Some(s) = ro_text(&doc, e.idx) {
                                mio.tree_headers.push(s);
                            }
                        }
                    }
                }
            }
            db.orgs.insert(name.to_owned(), mio);
        }
    }
    db.resolve_includes();
    Ok(db)
}

fn read_name_list(doc: &crate::Doc, idx: u32) -> Vec<String> {
    let mut out = Vec::new();
    for m in doc.members_ro(idx) {
        if let Some(s) = m.key {
            out.push(s.to_owned());
        } else if let Some(s) = ro_text(doc, m.idx) {
            out.push(s);
        }
    }
    out
}

fn parse_trait(doc: &crate::Doc, idx: u32) -> Option<MioTrait> {
    if !doc.is_container(idx) {
        return None;
    }
    let mut t = MioTrait::default();
    for f in doc.members_ro(idx) {
        let Some(k) = f.key else { continue };
        if k.eq_ignore_ascii_case("token") {
            t.token = ro_text(doc, f.idx);
        } else if k.eq_ignore_ascii_case("name") {
            t.name = ro_text(doc, f.idx).unwrap_or_default();
        } else if k.eq_ignore_ascii_case("icon") {
            t.icon = ro_text(doc, f.idx);
        } else if k.eq_ignore_ascii_case("relative_position_id") {
            t.relative_position_id = ro_text(doc, f.idx);
        } else if k.eq_ignore_ascii_case("position") && doc.is_container(f.idx) {
            let mut x = 0;
            let mut y = 0;
            for p in doc.members_ro(f.idx) {
                match p.key {
                    Some("x") => x = doc.val_int(p.idx).unwrap_or(0) as i32,
                    Some("y") => y = doc.val_int(p.idx).unwrap_or(0) as i32,
                    _ => {}
                }
            }
            t.position = Some((x, y));
        } else if k.eq_ignore_ascii_case("parent") && doc.is_container(f.idx) {
            t.parents = read_name_list(doc, f.idx);
            t.parent_mode = ParentMode::Any;
        } else if k.eq_ignore_ascii_case("any_parent") && doc.is_container(f.idx) {
            t.parents = read_name_list(doc, f.idx);
            t.parent_mode = ParentMode::AnyOf;
        } else if k.eq_ignore_ascii_case("all_parents") && doc.is_container(f.idx) {
            t.parents = read_name_list(doc, f.idx);
            t.parent_mode = ParentMode::AllOf;
        } else if k.ends_with("_bonus") && doc.is_container(f.idx) {
            let mut set = BTreeMap::new();
            for b in doc.members_ro(f.idx) {
                if let (Some(stat), Some(v)) = (b.key, doc.val_num(b.idx)) {
                    *set.entry(stat.to_owned()).or_insert(0.0) += v as f32;
                }
            }
            t.bonuses.insert(k.to_owned(), set);
        }
    }
    if t.name.is_empty() {
        if let Some(tok) = &t.token {
            t.name = tok.clone();
        } else {
            return None;
        }
    }
    Some(t)
}

impl MioDb {
    /// Resolve `include = …` chains: traits and category lists from the
    /// base are prepended, the child's own entries win for duplicate ids.
    pub fn resolve_includes(&mut self) {
        let names: Vec<String> = self.orgs.keys().cloned().collect();
        for name in names {
            let mut chain = Vec::new();
            let mut cur = Some(name.clone());
            let mut seen = BTreeSet::new();
            while let Some(n) = cur {
                if !seen.insert(n.clone()) {
                    break;
                }
                let Some(o) = self.orgs.get(&n) else { break };
                cur = o.include.clone();
                chain.push(n);
            }
            let mut merged = Mio::default();
            for n in chain.iter().rev() {
                let Some(o) = self.orgs.get(n) else { continue };
                if merged.name.is_empty() {
                    merged.name = o.name.clone();
                }
                merged.icon = o.icon.clone().or(merged.icon);
                if !o.equipment_type.is_empty() {
                    merged.equipment_type = o.equipment_type.clone();
                }
                if !o.research_categories.is_empty() {
                    merged.research_categories = o.research_categories.clone();
                }
                if o.initial_trait.is_some() {
                    merged.initial_trait = o.initial_trait.clone();
                }
                for t in &o.traits {
                    if let Some(pos) = merged.traits.iter().position(|x| x.id() == t.id()) {
                        merged.traits[pos] = t.clone();
                    } else {
                        merged.traits.push(t.clone());
                    }
                }
                for h in &o.tree_headers {
                    if !merged.tree_headers.contains(h) {
                        merged.tree_headers.push(h.clone());
                    }
                }
            }
            merged.include = None;
            if let Some(o) = self.orgs.get_mut(&name) {
                o.equipment_type = merged.equipment_type;
                o.research_categories = merged.research_categories;
                if o.icon.is_none() {
                    o.icon = merged.icon;
                }
                if o.initial_trait.is_none() {
                    o.initial_trait = merged.initial_trait;
                }
                let mut traits = merged.traits;
                for t in std::mem::take(&mut o.traits) {
                    if let Some(pos) = traits.iter().position(|x| x.id() == t.id()) {
                        traits[pos] = t;
                    } else {
                        traits.push(t);
                    }
                }
                o.traits = traits;
                for h in merged.tree_headers {
                    if !o.tree_headers.contains(&h) {
                        o.tree_headers.push(h);
                    }
                }
            }
        }
    }
}

/// Runtime state of one MIO attached to a country.
#[derive(Clone, Debug)]
pub struct MioState {
    pub org: String,
    /// Current size (starts at 1).
    pub size: u32,
    /// Funds toward the next size-up.
    pub funds: f32,
    /// Unspent trait points.
    pub points: u32,
    pub unlocked: BTreeSet<String>,
}

impl MioState {
    pub fn new(org: impl Into<String>) -> Self {
        Self { org: org.into(), size: 1, funds: 0.0, points: 0, unlocked: BTreeSet::new() }
    }

    /// Funds needed to go from `size` to `size + 1`:
    /// `FUNDS_FOR_SIZE_UP * size^FUNDS_FOR_SIZE_UP_LEVEL_POW`.
    pub fn size_up_cost(&self) -> f32 {
        FUNDS_FOR_SIZE_UP * (self.size as f32).powf(FUNDS_FOR_SIZE_UP_LEVEL_POW)
    }

    /// Add funds, sizing up as many times as possible. Each size-up grants
    /// [`UNLOCKED_TRAITS_PER_SIZE_UP`] trait points. Returns the number of
    /// size-ups.
    pub fn add_funds(&mut self, amount: f32) -> u32 {
        self.funds += amount.max(0.0);
        let mut ups = 0;
        while self.funds >= self.size_up_cost() {
            self.funds -= self.size_up_cost();
            self.size += 1;
            self.points += UNLOCKED_TRAITS_PER_SIZE_UP;
            ups += 1;
            if ups > 10_000 {
                break;
            }
        }
        ups
    }

    /// Funds from a manufacturer attached to a production line:
    /// `IC per day * FUNDS_FROM_MANUFACTURER_PER_IC_PER_DAY`.
    pub fn funds_from_production(&mut self, ic_per_day: f32) -> u32 {
        self.add_funds(ic_per_day * FUNDS_FROM_MANUFACTURER_PER_IC_PER_DAY)
    }

    /// Funds from a completed research:
    /// `research_cost * FUNDS_FOR_RESEARCH_COMPLETION_PER_RESEARCH_COST`.
    pub fn funds_from_research(&mut self, research_cost: f32) -> u32 {
        self.add_funds(research_cost * FUNDS_FOR_RESEARCH_COMPLETION_PER_RESEARCH_COST)
    }

    /// Whether `t`'s parent requirements are met by the unlocked set.
    pub fn can_unlock(&self, t: &MioTrait) -> bool {
        if self.points == 0 || self.unlocked.contains(t.id()) {
            return false;
        }
        if t.parents.is_empty() {
            return true;
        }
        match t.parent_mode {
            ParentMode::AllOf => t.parents.iter().all(|p| self.unlocked.contains(p)),
            ParentMode::Any | ParentMode::AnyOf => {
                t.parents.iter().any(|p| self.unlocked.contains(p))
            }
        }
    }

    /// Spend one point on `id`. `db` supplies the trait definition.
    pub fn unlock(&mut self, db: &MioDb, id: &str) -> Result<(), String> {
        let org = db.orgs.get(&self.org).ok_or_else(|| format!("unknown MIO {}", self.org))?;
        let t = org.trait_by_id(id).ok_or_else(|| format!("unknown trait {id}"))?;
        if !self.can_unlock(t) {
            return Err(format!("cannot unlock {id}: prerequisites or points missing"));
        }
        self.points -= 1;
        self.unlocked.insert(id.to_owned());
        Ok(())
    }

    /// Aggregate bonuses from the initial trait plus every unlocked trait.
    pub fn bonuses(&self, db: &MioDb) -> BTreeMap<String, BTreeMap<String, f32>> {
        let mut out: BTreeMap<String, BTreeMap<String, f32>> = BTreeMap::new();
        let Some(org) = db.orgs.get(&self.org) else { return out };
        let active = org
            .initial_trait
            .iter()
            .chain(org.traits.iter().filter(|t| self.unlocked.contains(t.id())));
        for t in active {
            for (kind, stats) in &t.bonuses {
                let entry = out.entry(kind.clone()).or_default();
                for (stat, v) in stats {
                    *entry.entry(stat.clone()).or_insert(0.0) += *v;
                }
            }
        }
        out
    }

    /// Whether this MIO can be assigned to an equipment category
    /// (`mio_cat_eq_*`), as listed in the org's `equipment_type`.
    pub fn supports_equipment(&self, db: &MioDb, category: &str) -> bool {
        db.orgs
            .get(&self.org)
            .map(|o| o.equipment_type.iter().any(|c| c == category))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trait_(id: &str, parents: &[&str], mode: ParentMode) -> MioTrait {
        MioTrait {
            token: Some(id.to_owned()),
            name: id.to_owned(),
            parents: parents.iter().map(|s| (*s).to_owned()).collect(),
            parent_mode: mode,
            ..Default::default()
        }
    }

    fn synthetic_db() -> MioDb {
        let mut root = trait_("root", &[], ParentMode::Any);
        root.bonuses.insert(
            "equipment_bonus".into(),
            BTreeMap::from([("reliability".into(), 0.05)]),
        );
        let mut child = trait_("child", &["root"], ParentMode::AllOf);
        child.bonuses.insert(
            "equipment_bonus".into(),
            BTreeMap::from([("maximum_speed".into(), 0.10)]),
        );
        let mut prod = trait_("prod", &["root"], ParentMode::AnyOf);
        prod.bonuses.insert(
            "production_bonus".into(),
            BTreeMap::from([("production_efficiency".into(), 0.05)]),
        );
        let org = Mio {
            name: "test_mio".into(),
            equipment_type: vec!["mio_cat_eq_all_light_tank".into()],
            initial_trait: Some(MioTrait {
                name: "init".into(),
                bonuses: BTreeMap::from([(
                    "equipment_bonus".to_owned(),
                    BTreeMap::from([("build_cost_ic".to_owned(), -0.05)]),
                )]),
                ..Default::default()
            }),
            traits: vec![root, child, prod],
            ..Default::default()
        };
        MioDb { orgs: BTreeMap::from([("test_mio".into(), org)]) }
    }

    #[test]
    fn synthetic_size_up_grants_points() {
        let mut s = MioState::new("test_mio");
        assert_eq!(s.size_up_cost(), FUNDS_FOR_SIZE_UP);
        assert_eq!(s.add_funds(699.0), 0);
        assert_eq!(s.size, 1);
        assert_eq!(s.add_funds(1.0), 1);
        assert_eq!(s.size, 2);
        assert_eq!(s.points, UNLOCKED_TRAITS_PER_SIZE_UP);
        // second level costs 700 * 2^1.8
        assert!((s.size_up_cost() - 700.0 * 2f32.powf(1.8)).abs() < 1e-2);
    }

    #[test]
    fn synthetic_parent_gating_and_bonus_aggregation() {
        let db = synthetic_db();
        let mut s = MioState::new("test_mio");
        s.points = 3;
        assert!(s.unlock(&db, "child").is_err(), "root must come first");
        s.unlock(&db, "root").unwrap();
        s.unlock(&db, "child").unwrap();
        // AnyOf parent with root unlocked
        s.unlock(&db, "prod").unwrap();
        let b = s.bonuses(&db);
        assert!((b["equipment_bonus"]["reliability"] - 0.05).abs() < 1e-6);
        assert!((b["equipment_bonus"]["maximum_speed"] - 0.10).abs() < 1e-6);
        assert!((b["equipment_bonus"]["build_cost_ic"] + 0.05).abs() < 1e-6);
        assert!((b["production_bonus"]["production_efficiency"] - 0.05).abs() < 1e-6);
    }

    #[test]
    fn synthetic_equipment_support_and_funding() {
        let db = synthetic_db();
        let mut s = MioState::new("test_mio");
        assert!(s.supports_equipment(&db, "mio_cat_eq_all_light_tank"));
        assert!(!s.supports_equipment(&db, "mio_cat_eq_all_ship_hull"));
        let ups = s.funds_from_production(7000.0);
        assert_eq!(ups, 1);
        assert_eq!(s.points, 1);
    }

    fn game_dir() -> Option<std::path::PathBuf> {
        std::env::var_os("HOI4_DIR").filter(|v| !v.is_empty()).map(std::path::PathBuf::from)
    }

    #[test]
    fn real_mio_db_loads_generic_tank_org() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run real MIO test");
            return;
        };
        let db = load_mio_db(&dir).unwrap();
        assert!(db.orgs.len() > 100, "MIOs: {}", db.orgs.len());
        let tank = db.orgs.get("generic_tank_organization").expect("generic tank MIO");
        assert!(tank.traits.len() > 10, "traits: {}", tank.traits.len());
        assert!(!tank.equipment_type.is_empty());
        let init = tank.initial_trait.as_ref().expect("initial trait");
        assert!(init.bonus("equipment_bonus", "build_cost_ic") < 0.0);
        assert!(tank.traits.iter().any(|t| t.bonuses.contains_key("production_bonus")));
    }

    #[test]
    fn real_mio_include_is_resolved() {
        let Some(dir) = game_dir() else { return };
        let db = load_mio_db(&dir).unwrap();
        let debug = db.orgs.get("DEBUG_generic_tank_organization").expect("debug org");
        let base = db.orgs.get("generic_tank_organization").unwrap();
        assert_eq!(debug.equipment_type, base.equipment_type);
        assert!(debug.traits.len() >= base.traits.len());
    }
}
