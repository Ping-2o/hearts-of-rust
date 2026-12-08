//! Equipment designers (tank / ship / aircraft) — the NSB, MtG and BBA
//! module systems.
//!
//! Data sources (shipped):
//! * `common/units/equipment/*.txt` — equipment archetypes, variants and
//!   their `module_slots` (tank chassis, ship hulls, plane airframes).
//! * `common/units/equipment/modules/*.txt` — `equipment_modules` with
//!   `add_stats` / `multiply_stats` / `xp_cost`.
//! * `common/defines/00_defines.lua` (`NProduction`) for the XP costs of
//!   adding / replacing / converting / removing a module.
//!
//! Binary evidence (Binary Ninja, `hoi4.bndb`): the designer UI item types
//! are `CDesignerEquipmentVariantItem`, `CDesignerEquipmentCreatorItem` and
//! `CDesignerEquipmentRoleItem`
//! (`CClickableStandardGridBoxItem<...>::OnButtonClicked`, 0x101a6e090,
//! 0x101a6f580, 0x101a70a70), and variants are persisted through
//! `CPersistent::CCreateEquipmentVariantCommand` /
//! `CUpdateEquipmentVariantCommand` (command registrators at
//! 0x1010bda60 / 0x1010be110). The concrete `CEquipmentDesigner` class is
//! stripped; its behaviour is reconstructed from the shipped script data
//! below and the `NProduction` constants.
//!
//! Stat aggregation: a design starts from the archetype's own stats, then
//! every mounted module contributes `add_stats` and `multiply_stats`.
//! `stat = (base + Σ add) * (1 + Σ multiply)`.

use crate::{par_map_indexed, ro_text, text_doc, Error};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// `NProduction::EQUIPMENT_MODULE_ADD_XP_COST` (`00_defines.lua:671`).
pub const MODULE_ADD_XP_COST: f32 = 5.0;
/// `NProduction::EQUIPMENT_MODULE_REPLACE_XP_COST` (`00_defines.lua:672`).
pub const MODULE_REPLACE_XP_COST: f32 = 6.0;
/// `NProduction::EQUIPMENT_MODULE_CONVERT_XP_COST` (`00_defines.lua:673`).
pub const MODULE_CONVERT_XP_COST: f32 = 3.0;
/// `NProduction::EQUIPMENT_MODULE_REMOVE_XP_COST` (`00_defines.lua:674`).
pub const MODULE_REMOVE_XP_COST: f32 = 1.0;

/// Which designer a piece of equipment belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DesignerKind {
    Tank,
    Ship,
    Plane,
    Other,
}

impl DesignerKind {
    /// Classify by the archetype's `type` / `interface_category` /
    /// equipment name, mirroring the shipped file layout
    /// (`tank_chassis`, `ship_hull_*`, `*_airframe`).
    pub fn classify(name: &str, type_: Option<&str>, interface_category: Option<&str>) -> Self {
        let mut hay = name.to_ascii_lowercase();
        if let Some(t) = type_ {
            hay.push(' ');
            hay.push_str(&t.to_ascii_lowercase());
        }
        if let Some(i) = interface_category {
            hay.push(' ');
            hay.push_str(&i.to_ascii_lowercase());
        }
        if hay.contains("tank") || hay.contains("armor") {
            DesignerKind::Tank
        } else if hay.contains("ship") || hay.contains("naval") || hay.contains("hull") {
            DesignerKind::Ship
        } else if hay.contains("plane") || hay.contains("air") || hay.contains("airframe") {
            DesignerKind::Plane
        } else {
            DesignerKind::Other
        }
    }
}

/// One selectable equipment module (`equipment_modules = { … }`).
#[derive(Clone, Debug, Default)]
pub struct EquipmentModule {
    pub name: String,
    pub abbreviation: Option<String>,
    /// `category = tank_engine_type` (matched by a slot's
    /// `allowed_module_categories`).
    pub category: Option<String>,
    pub add_stats: BTreeMap<String, f32>,
    pub multiply_stats: BTreeMap<String, f32>,
    /// `build_cost_resources = { chromium = 1 … }`.
    pub build_cost_resources: BTreeMap<String, i64>,
    /// Explicit `xp_cost` (plane/ship modules define it; tank modules
    /// fall back to the `NProduction` defaults).
    pub xp_cost: Option<f32>,
}

impl EquipmentModule {
    /// XP needed to mount this module in an empty slot.
    pub fn mount_xp_cost(&self) -> f32 {
        self.xp_cost.unwrap_or(MODULE_ADD_XP_COST)
    }
}

/// One slot in an archetype's `module_slots = { … }`.
#[derive(Clone, Debug, Default)]
pub struct ModuleSlot {
    pub name: String,
    pub required: bool,
    pub allowed_categories: Vec<String>,
}

impl ModuleSlot {
    pub fn allows(&self, module: &EquipmentModule) -> bool {
        match module.category.as_deref() {
            Some(cat) => self.allowed_categories.iter().any(|c| c == cat),
            None => self.allowed_categories.is_empty(),
        }
    }
}

/// An equipment archetype or variant (`equipments = { … }` entry).
#[derive(Clone, Debug, Default)]
pub struct EquipmentArchetype {
    pub name: String,
    pub year: Option<i64>,
    pub is_archetype: bool,
    pub is_buildable: bool,
    /// Parent archetype for variants (`archetype = light_tank_chassis`).
    pub archetype: Option<String>,
    pub type_: Option<String>,
    pub group_by: Option<String>,
    pub interface_category: Option<String>,
    pub priority: Option<i64>,
    pub max_level: Option<i64>,
    pub visual_level: Option<i64>,
    /// Numeric stats written directly on the archetype
    /// (`armor_value`, `maximum_speed`, `build_cost_ic`, …).
    pub base_stats: BTreeMap<String, f32>,
    /// `resources = { steel = 2 … }`.
    pub resources: BTreeMap<String, i64>,
    /// `upgrades = { tank_armor_upgrade … }`.
    pub upgrades: Vec<String>,
    /// `default_modules = { fixed_ship_engine_slot = light_ship_engine_2 … }`.
    pub default_modules: BTreeMap<String, String>,
    /// `module_add_stats_multiplier = { soft_attack = -0.05 … }`:
    /// scales what mounted modules add.
    pub module_add_stats_multiplier: BTreeMap<String, f32>,
    /// Empty when the entry says `module_slots = inherit`; resolved
    /// through [`EquipmentDb::slots_for`].
    pub module_slots: Vec<ModuleSlot>,
    pub inherits_slots: bool,
}

impl EquipmentArchetype {
    pub fn kind(&self) -> DesignerKind {
        DesignerKind::classify(
            &self.name,
            self.type_.as_deref(),
            self.interface_category.as_deref(),
        )
    }
}

/// Everything loaded from the equipment scripts.
#[derive(Clone, Debug, Default)]
pub struct EquipmentDb {
    pub modules: BTreeMap<String, EquipmentModule>,
    pub archetypes: BTreeMap<String, EquipmentArchetype>,
}

/// Recursively collect `.txt` files under `dir`, sorted for determinism.
pub(crate) fn txt_files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| Error(format!("{}: {e}", d.display())))?;
        for entry in rd {
            let p = entry.map_err(|e| Error(format!("{}: {e}", d.display())))?.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|x| x == "txt").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Metadata keys on an equipment entry that are not combat / economy stats.
const NON_STAT_KEYS: &[&str] = &[
    "year",
    "priority",
    "max_level",
    "visual_level",
    "is_archetype",
    "is_buildable",
    "is_convertable",
    "archetype",
    "group_by",
    "type",
    "picture",
    "interface_category",
    "upgrades",
    "module_slots",
    "default_modules",
    "module_add_stats_multiplier",
    "resources",
    "can_be_produced",
    "allowed",
    "allowed_module_categories",
    "visible",
    "ai",
    "parent",
];

/// Load every equipment archetype/module from `common/units/equipment`.
pub fn load_equipment_db(game_dir: &Path) -> Result<EquipmentDb, Error> {
    let root = game_dir.join("common/units/equipment");
    let files = txt_files(&root)?;
    let parsed = par_map_indexed(&files, |_i, file| -> Result<EquipmentDb, Error> {
        let doc = text_doc(file)?;
        let mut db = EquipmentDb::default();
        for wrapper in doc.members_ro(0) {
            let Some(wkey) = wrapper.key else { continue };
            if !doc.is_container(wrapper.idx) {
                continue;
            }
            if wkey.eq_ignore_ascii_case("equipments") {
                parse_equipments(&doc, wrapper.idx, &mut db);
            } else if wkey.eq_ignore_ascii_case("equipment_modules") {
                parse_modules(&doc, wrapper.idx, &mut db);
            }
        }
        Ok(db)
    })?;
    let mut db = EquipmentDb::default();
    for batch in parsed {
        db.modules.extend(batch.modules);
        db.archetypes.extend(batch.archetypes);
    }
    Ok(db)
}

fn parse_modules(doc: &crate::Doc, idx: u32, db: &mut EquipmentDb) {
    for m in doc.members_ro(idx) {
        let Some(name) = m.key else { continue };
        if !doc.is_container(m.idx) || name.eq_ignore_ascii_case("limit") {
            continue;
        }
        let mut module = EquipmentModule { name: name.to_owned(), ..Default::default() };
        for f in doc.members_ro(m.idx) {
            let Some(k) = f.key else { continue };
            if k.eq_ignore_ascii_case("abbreviation") {
                module.abbreviation = ro_text(doc, f.idx);
            } else if k.eq_ignore_ascii_case("category") {
                module.category = ro_text(doc, f.idx);
            } else if k.eq_ignore_ascii_case("xp_cost") {
                module.xp_cost = doc.val_num(f.idx).map(|v| v as f32);
            } else if k.eq_ignore_ascii_case("add_stats") {
                read_stat_map(doc, f.idx, &mut module.add_stats);
            } else if k.eq_ignore_ascii_case("multiply_stats") {
                read_stat_map(doc, f.idx, &mut module.multiply_stats);
            } else if k.eq_ignore_ascii_case("build_cost_resources") && doc.is_container(f.idx) {
                for r in doc.members_ro(f.idx) {
                    if let (Some(res), Some(n)) = (r.key, doc.val_int(r.idx)) {
                        module.build_cost_resources.insert(res.to_owned(), n);
                    }
                }
            }
        }
        db.modules.insert(name.to_owned(), module);
    }
}

fn parse_equipments(doc: &crate::Doc, idx: u32, db: &mut EquipmentDb) {
    for m in doc.members_ro(idx) {
        let Some(name) = m.key else { continue };
        if !doc.is_container(m.idx) {
            continue;
        }
        let mut eq = EquipmentArchetype { name: name.to_owned(), ..Default::default() };
        for f in doc.members_ro(m.idx) {
            let Some(k) = f.key else { continue };
            if k.eq_ignore_ascii_case("year") {
                eq.year = doc.val_int(f.idx);
            } else if k.eq_ignore_ascii_case("is_archetype") {
                eq.is_archetype = doc.val_bool(f.idx).unwrap_or(false);
            } else if k.eq_ignore_ascii_case("is_buildable") {
                eq.is_buildable = doc.val_bool(f.idx).unwrap_or(true);
            } else if k.eq_ignore_ascii_case("archetype") {
                eq.archetype = ro_text(doc, f.idx);
            } else if k.eq_ignore_ascii_case("type") {
                eq.type_ = ro_text(doc, f.idx);
            } else if k.eq_ignore_ascii_case("group_by") {
                eq.group_by = ro_text(doc, f.idx);
            } else if k.eq_ignore_ascii_case("interface_category") {
                eq.interface_category = ro_text(doc, f.idx);
            } else if k.eq_ignore_ascii_case("priority") {
                eq.priority = doc.val_int(f.idx);
            } else if k.eq_ignore_ascii_case("max_level") {
                eq.max_level = doc.val_int(f.idx);
            } else if k.eq_ignore_ascii_case("visual_level") {
                eq.visual_level = doc.val_int(f.idx);
            } else if k.eq_ignore_ascii_case("upgrades") && doc.is_container(f.idx) {
                for u in doc.members_ro(f.idx) {
                    if let Some(s) = u.key {
                        eq.upgrades.push(s.to_owned());
                    }
                }
            } else if k.eq_ignore_ascii_case("default_modules") && doc.is_container(f.idx) {
                for d in doc.members_ro(f.idx) {
                    if let (Some(slot), Some(m)) = (d.key, ro_text(doc, d.idx)) {
                        if m != "empty" {
                            eq.default_modules.insert(slot.to_owned(), m);
                        }
                    }
                }
            } else if k.eq_ignore_ascii_case("module_add_stats_multiplier")
                && doc.is_container(f.idx)
            {
                read_stat_map(doc, f.idx, &mut eq.module_add_stats_multiplier);
            } else if k.eq_ignore_ascii_case("resources") && doc.is_container(f.idx) {
                for r in doc.members_ro(f.idx) {
                    if let (Some(res), Some(n)) = (r.key, doc.val_int(r.idx)) {
                        eq.resources.insert(res.to_owned(), n);
                    }
                }
            } else if k.eq_ignore_ascii_case("module_slots") {
                if doc.is_container(f.idx) {
                    parse_slots(doc, f.idx, &mut eq.module_slots);
                } else if ro_text(doc, f.idx).as_deref() == Some("inherit") {
                    eq.inherits_slots = true;
                }
            } else if !NON_STAT_KEYS.iter().any(|x| k.eq_ignore_ascii_case(x)) {
                if let Some(v) = doc.val_num(f.idx) {
                    eq.base_stats.insert(k.to_owned(), v as f32);
                }
            }
        }
        db.archetypes.insert(name.to_owned(), eq);
    }
}

fn parse_slots(doc: &crate::Doc, idx: u32, slots: &mut Vec<ModuleSlot>) {
    for s in doc.members_ro(idx) {
        let Some(name) = s.key else { continue };
        if !doc.is_container(s.idx) {
            continue;
        }
        let mut slot = ModuleSlot { name: name.to_owned(), ..Default::default() };
        for f in doc.members_ro(s.idx) {
            let Some(k) = f.key else { continue };
            if k.eq_ignore_ascii_case("required") {
                slot.required = doc.val_bool(f.idx).unwrap_or(false);
            } else if k.eq_ignore_ascii_case("allowed_module_categories")
                && doc.is_container(f.idx)
            {
                for c in doc.members_ro(f.idx) {
                    if let Some(cat) = c.key {
                        slot.allowed_categories.push(cat.to_owned());
                    } else if let Some(cat) = ro_text(doc, c.idx) {
                        slot.allowed_categories.push(cat);
                    }
                }
            }
        }
        slots.push(slot);
    }
}

fn read_stat_map(doc: &crate::Doc, idx: u32, out: &mut BTreeMap<String, f32>) {
    if !doc.is_container(idx) {
        return;
    }
    for m in doc.members_ro(idx) {
        if let (Some(k), Some(v)) = (m.key, doc.val_num(m.idx)) {
            *out.entry(k.to_owned()).or_insert(0.0) += v as f32;
        }
    }
}

impl EquipmentDb {
    /// Resolve an archetype's slots, following `module_slots = inherit`
    /// and `archetype = …` chains. Slots declared by the child override a
    /// parent slot of the same name and otherwise append in order.
    pub fn slots_for(&self, name: &str) -> Vec<ModuleSlot> {
        let mut chain = Vec::new();
        let mut cur = Some(name);
        let mut seen = BTreeSet::new();
        while let Some(n) = cur {
            if !seen.insert(n.to_owned()) {
                break;
            }
            let Some(eq) = self.archetypes.get(n) else { break };
            chain.push(eq);
            cur = eq.archetype.as_deref();
        }
        let mut slots: Vec<ModuleSlot> = Vec::new();
        for eq in chain.iter().rev() {
            if eq.inherits_slots && eq.module_slots.is_empty() {
                continue;
            }
            for s in &eq.module_slots {
                if let Some(existing) = slots.iter_mut().find(|x| x.name == s.name) {
                    *existing = s.clone();
                } else {
                    slots.push(s.clone());
                }
            }
        }
        slots
    }

    /// Archetype base stats with parent values inherited (child wins).
    pub fn base_stats_for(&self, name: &str) -> BTreeMap<String, f32> {
        let mut chain = Vec::new();
        let mut cur = Some(name);
        let mut seen = BTreeSet::new();
        while let Some(n) = cur {
            if !seen.insert(n.to_owned()) {
                break;
            }
            let Some(eq) = self.archetypes.get(n) else { break };
            chain.push(eq);
            cur = eq.archetype.as_deref();
        }
        let mut out = BTreeMap::new();
        for eq in chain.iter().rev() {
            out.extend(eq.base_stats.iter().map(|(k, v)| (k.clone(), *v)));
        }
        out
    }

    /// Archetype resource cost with parent values inherited.
    pub fn resources_for(&self, name: &str) -> BTreeMap<String, i64> {
        let mut chain = Vec::new();
        let mut cur = Some(name);
        let mut seen = BTreeSet::new();
        while let Some(n) = cur {
            if !seen.insert(n.to_owned()) {
                break;
            }
            let Some(eq) = self.archetypes.get(n) else { break };
            chain.push(eq);
            cur = eq.archetype.as_deref();
        }
        let mut out = BTreeMap::new();
        for eq in chain.iter().rev() {
            out.extend(eq.resources.iter().map(|(k, v)| (k.clone(), *v)));
        }
        out
    }

    /// `default_modules` of a variant, inherited along the `archetype` chain.
    pub fn default_modules_for(&self, name: &str) -> BTreeMap<String, String> {
        let mut chain = Vec::new();
        let mut cur = Some(name);
        let mut seen = BTreeSet::new();
        while let Some(n) = cur {
            if !seen.insert(n.to_owned()) {
                break;
            }
            let Some(eq) = self.archetypes.get(n) else { break };
            chain.push(eq);
            cur = eq.archetype.as_deref();
        }
        let mut out = BTreeMap::new();
        for eq in chain.iter().rev() {
            out.extend(eq.default_modules.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        out
    }

    /// `module_add_stats_multiplier` of an entry (child wins over parent).
    pub fn module_add_multipliers_for(&self, name: &str) -> BTreeMap<String, f32> {
        let mut chain = Vec::new();
        let mut cur = Some(name);
        let mut seen = BTreeSet::new();
        while let Some(n) = cur {
            if !seen.insert(n.to_owned()) {
                break;
            }
            let Some(eq) = self.archetypes.get(n) else { break };
            chain.push(eq);
            cur = eq.archetype.as_deref();
        }
        let mut out = BTreeMap::new();
        for eq in chain.iter().rev() {
            out.extend(eq.module_add_stats_multiplier.iter().map(|(k, v)| (k.clone(), *v)));
        }
        out
    }

    /// Modules whose category is allowed by `slot`.
    pub fn modules_for_slot(&self, slot: &ModuleSlot) -> Vec<&EquipmentModule> {
        self.modules.values().filter(|m| slot.allows(m)).collect()
    }

    /// Archetypes belonging to one designer (tank / ship / plane).
    pub fn archetypes_of_kind(&self, kind: DesignerKind) -> Vec<&EquipmentArchetype> {
        self.archetypes.values().filter(|e| e.kind() == kind).collect()
    }
}

/// A concrete equipment variant: an archetype plus one module per slot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EquipmentDesign {
    pub archetype: String,
    pub modules: BTreeMap<String, String>,
}

/// Fully aggregated stats of a design.
#[derive(Clone, Debug, Default)]
pub struct DesignStats {
    /// `(base + Σ add) * (1 + Σ multiply)` per stat.
    pub stats: BTreeMap<String, f32>,
    pub resources: BTreeMap<String, i64>,
    /// Total XP to mount every module (module `xp_cost`, else
    /// [`MODULE_ADD_XP_COST`]).
    pub xp_cost: f32,
}

impl EquipmentDesign {
    pub fn new(archetype: impl Into<String>) -> Self {
        Self { archetype: archetype.into(), modules: BTreeMap::new() }
    }

    /// A design pre-filled with the archetype's `default_modules`.
    pub fn with_defaults(db: &EquipmentDb, archetype: impl Into<String>) -> Self {
        let archetype = archetype.into();
        let mut d = Self::new(archetype.clone());
        let defaults = db.default_modules_for(&archetype);
        for (slot, module) in defaults {
            // Ignore defaults the current data does not resolve.
            let _ = d.mount(db, &slot, &module);
        }
        d
    }

    /// Mount `module` in `slot`, validating the slot and category.
    pub fn mount(
        &mut self,
        db: &EquipmentDb,
        slot: &str,
        module: &str,
    ) -> Result<(), String> {
        let slots = db.slots_for(&self.archetype);
        let Some(s) = slots.iter().find(|s| s.name == slot) else {
            return Err(format!("unknown slot {slot} on {}", self.archetype));
        };
        let Some(m) = db.modules.get(module) else {
            return Err(format!("unknown module {module}"));
        };
        if !s.allows(m) {
            return Err(format!(
                "module {module} (category {:?}) not allowed in slot {slot}",
                m.category
            ));
        }
        self.modules.insert(slot.to_owned(), module.to_owned());
        Ok(())
    }

    /// Check required slots are filled and every module is legal.
    pub fn validate(&self, db: &EquipmentDb) -> Result<(), String> {
        if !db.archetypes.contains_key(&self.archetype) {
            return Err(format!("unknown archetype {}", self.archetype));
        }
        let slots = db.slots_for(&self.archetype);
        for s in &slots {
            if s.required && !self.modules.contains_key(&s.name) {
                return Err(format!("required slot {} is empty", s.name));
            }
        }
        for (slot, module) in &self.modules {
            let Some(s) = slots.iter().find(|s| &s.name == slot) else {
                return Err(format!("unknown slot {slot}"));
            };
            let Some(m) = db.modules.get(module) else {
                return Err(format!("unknown module {module}"));
            };
            if !s.allows(m) {
                return Err(format!("module {module} not allowed in slot {slot}"));
            }
        }
        Ok(())
    }

    /// Aggregate base stats plus every mounted module.
    pub fn compute(&self, db: &EquipmentDb) -> Result<DesignStats, String> {
        self.validate(db)?;
        let mut stats = db.base_stats_for(&self.archetype);
        let mut resources = db.resources_for(&self.archetype);
        let add_mult = db.module_add_multipliers_for(&self.archetype);
        let mut mult: BTreeMap<String, f32> = BTreeMap::new();
        let mut xp_cost = 0.0;
        for module in self.modules.values() {
            let Some(m) = db.modules.get(module) else { continue };
            xp_cost += m.mount_xp_cost();
            for (k, v) in &m.add_stats {
                let scale = 1.0 + add_mult.get(k).copied().unwrap_or(0.0);
                *stats.entry(k.clone()).or_insert(0.0) += *v * scale;
            }
            for (k, v) in &m.multiply_stats {
                *mult.entry(k.clone()).or_insert(0.0) += *v;
            }
            for (k, v) in &m.build_cost_resources {
                *resources.entry(k.clone()).or_insert(0) += *v;
            }
        }
        for (k, m) in mult {
            let base = stats.get(&k).copied().unwrap_or(0.0);
            stats.insert(k, base * (1.0 + m));
        }
        Ok(DesignStats { stats, resources, xp_cost })
    }
}

/// XP for changing one slot from `old` to `new` (`None` = empty slot).
///
/// Uses the module's own `xp_cost` when it defines one; otherwise the
/// `NProduction` defaults: add 5, convert 3 (same category), replace 6,
/// remove 1.
pub fn module_change_xp(
    db: &EquipmentDb,
    old: Option<&str>,
    new: Option<&str>,
) -> f32 {
    match (old, new) {
        (None, None) => 0.0,
        (None, Some(n)) => db.modules.get(n).map(|m| m.mount_xp_cost()).unwrap_or(MODULE_ADD_XP_COST),
        (Some(_), None) => MODULE_REMOVE_XP_COST,
        (Some(o), Some(n)) if o == n => 0.0,
        (Some(o), Some(n)) => {
            if let Some(m) = db.modules.get(n) {
                if m.xp_cost.is_some() {
                    return m.xp_cost.unwrap_or(MODULE_ADD_XP_COST);
                }
            }
            let oc = db.modules.get(o).and_then(|m| m.category.clone());
            let nc = db.modules.get(n).and_then(|m| m.category.clone());
            if oc.is_some() && oc == nc {
                MODULE_CONVERT_XP_COST
            } else {
                MODULE_REPLACE_XP_COST
            }
        }
    }
}

/// A named, saved variant ready to be handed to production.
#[derive(Clone, Debug)]
pub struct EquipmentVariant {
    pub name: String,
    pub design: EquipmentDesign,
    pub stats: DesignStats,
}

/// The designer's variant store and XP balance.
#[derive(Clone, Debug, Default)]
pub struct EquipmentDesigner {
    pub xp: f32,
    pub variants: BTreeMap<String, EquipmentVariant>,
}

impl EquipmentDesigner {
    pub fn new(xp: f32) -> Self {
        Self { xp, variants: BTreeMap::new() }
    }

    /// Create a variant, spending the design's XP. Returns the variant name.
    pub fn create_variant(
        &mut self,
        db: &EquipmentDb,
        name: &str,
        design: EquipmentDesign,
    ) -> Result<String, String> {
        let stats = design.compute(db)?;
        if stats.xp_cost > self.xp {
            return Err(format!("need {:.0} XP, have {:.0}", stats.xp_cost, self.xp));
        }
        self.xp -= stats.xp_cost;
        self.variants.insert(
            name.to_owned(),
            EquipmentVariant { name: name.to_owned(), design, stats },
        );
        Ok(name.to_owned())
    }

    /// Change one module on an existing variant, charging only the delta.
    pub fn modify_variant(
        &mut self,
        db: &EquipmentDb,
        name: &str,
        slot: &str,
        module: Option<&str>,
    ) -> Result<f32, String> {
        let Some(v) = self.variants.get(name) else {
            return Err(format!("unknown variant {name}"));
        };
        let old = v.design.modules.get(slot).map(|s| s.as_str());
        let cost = module_change_xp(db, old, module);
        if cost > self.xp {
            return Err(format!("need {cost:.0} XP, have {:.0}", self.xp));
        }
        let mut design = v.design.clone();
        match module {
            Some(m) => design.mount(db, slot, m)?,
            None => {
                design.modules.remove(slot);
            }
        }
        let stats = design.compute(db)?;
        self.xp -= cost;
        self.variants.insert(
            name.to_owned(),
            EquipmentVariant { name: name.to_owned(), design, stats },
        );
        Ok(cost)
    }

    /// Hand a saved variant to the production queue.
    pub fn production_order(&self, name: &str, factories: u32) -> Option<ProductionOrder> {
        let v = self.variants.get(name)?;
        Some(ProductionOrder {
            equipment: v.name.clone(),
            archetype: v.design.archetype.clone(),
            factories,
            build_cost_ic: v.stats.stats.get("build_cost_ic").copied().unwrap_or(0.0),
        })
    }
}

/// Minimal production-queue entry produced by the designer.
#[derive(Clone, Debug, PartialEq)]
pub struct ProductionOrder {
    pub equipment: String,
    pub archetype: String,
    pub factories: u32,
    pub build_cost_ic: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_db() -> EquipmentDb {
        let mut db = EquipmentDb::default();
        db.modules.insert(
            "engine_gas".into(),
            EquipmentModule {
                name: "engine_gas".into(),
                category: Some("engine_type".into()),
                add_stats: BTreeMap::from([
                    ("maximum_speed".into(), 0.5),
                    ("build_cost_ic".into(), 1.0),
                ]),
                multiply_stats: BTreeMap::from([("maximum_speed".into(), 0.15)]),
                ..Default::default()
            },
        );
        db.modules.insert(
            "armor_cast".into(),
            EquipmentModule {
                name: "armor_cast".into(),
                category: Some("armor_type".into()),
                add_stats: BTreeMap::from([("armor_value".into(), 2.0)]),
                multiply_stats: BTreeMap::from([("armor_value".into(), 0.1)]),
                build_cost_resources: BTreeMap::from([("chromium".into(), 1)]),
                ..Default::default()
            },
        );
        db.archetypes.insert(
            "test_chassis".into(),
            EquipmentArchetype {
                name: "test_chassis".into(),
                is_archetype: true,
                type_: Some("armor".into()),
                base_stats: BTreeMap::from([
                    ("maximum_speed".into(), 10.0),
                    ("armor_value".into(), 20.0),
                    ("build_cost_ic".into(), 8.0),
                ]),
                resources: BTreeMap::from([("steel".into(), 2)]),
                module_slots: vec![
                    ModuleSlot {
                        name: "engine_slot".into(),
                        required: true,
                        allowed_categories: vec!["engine_type".into()],
                    },
                    ModuleSlot {
                        name: "armor_slot".into(),
                        required: true,
                        allowed_categories: vec!["armor_type".into()],
                    },
                ],
                ..Default::default()
            },
        );
        db
    }

    #[test]
    fn synthetic_stats_aggregate_add_then_multiply() {
        let db = synthetic_db();
        let mut design = EquipmentDesign::new("test_chassis");
        design.mount(&db, "engine_slot", "engine_gas").unwrap();
        design.mount(&db, "armor_slot", "armor_cast").unwrap();
        let stats = design.compute(&db).unwrap();
        // (10 + 0.5) * 1.15
        assert!((stats.stats["maximum_speed"] - 12.075).abs() < 1e-4);
        // (20 + 2) * 1.10
        assert!((stats.stats["armor_value"] - 24.2).abs() < 1e-4);
        // 8 + 1 (no multiplier on build cost)
        assert!((stats.stats["build_cost_ic"] - 9.0).abs() < 1e-4);
        assert_eq!(stats.resources["steel"], 2);
        assert_eq!(stats.resources["chromium"], 1);
        assert_eq!(stats.xp_cost, MODULE_ADD_XP_COST * 2.0);
    }

    #[test]
    fn synthetic_slot_rejects_wrong_category() {
        let db = synthetic_db();
        let mut design = EquipmentDesign::new("test_chassis");
        assert!(design.mount(&db, "engine_slot", "armor_cast").is_err());
        assert!(design.mount(&db, "nope", "engine_gas").is_err());
    }

    #[test]
    fn synthetic_required_slot_validation() {
        let db = synthetic_db();
        let design = EquipmentDesign::new("test_chassis");
        assert!(design.validate(&db).is_err());
    }

    #[test]
    fn synthetic_xp_costs_add_convert_replace_remove() {
        let mut db = synthetic_db();
        db.modules.insert(
            "engine_diesel".into(),
            EquipmentModule {
                name: "engine_diesel".into(),
                category: Some("engine_type".into()),
                ..Default::default()
            },
        );
        assert_eq!(module_change_xp(&db, None, Some("engine_gas")), MODULE_ADD_XP_COST);
        assert_eq!(
            module_change_xp(&db, Some("engine_gas"), Some("engine_diesel")),
            MODULE_CONVERT_XP_COST
        );
        assert_eq!(
            module_change_xp(&db, Some("engine_gas"), Some("armor_cast")),
            MODULE_REPLACE_XP_COST
        );
        assert_eq!(module_change_xp(&db, Some("engine_gas"), None), MODULE_REMOVE_XP_COST);
    }

    #[test]
    fn synthetic_designer_spends_xp_and_queues_production() {
        let db = synthetic_db();
        let mut design = EquipmentDesign::new("test_chassis");
        design.mount(&db, "engine_slot", "engine_gas").unwrap();
        design.mount(&db, "armor_slot", "armor_cast").unwrap();
        let mut designer = EquipmentDesigner::new(10.0);
        designer.create_variant(&db, "test_tank", design).unwrap();
        assert_eq!(designer.xp, 0.0);
        assert!(designer.create_variant(&db, "again", EquipmentDesign::new("test_chassis")).is_err());
        let order = designer.production_order("test_tank", 5).unwrap();
        assert_eq!(order.factories, 5);
        assert_eq!(order.archetype, "test_chassis");
    }

    #[test]
    fn synthetic_kind_classification() {
        assert_eq!(DesignerKind::classify("light_tank_chassis", Some("armor"), None), DesignerKind::Tank);
        assert_eq!(DesignerKind::classify("ship_hull_light", None, Some("naval")), DesignerKind::Ship);
        assert_eq!(DesignerKind::classify("fighter_airframe", None, Some("air")), DesignerKind::Plane);
        assert_eq!(DesignerKind::classify("infantry_equipment", Some("infantry"), None), DesignerKind::Other);
    }

    fn game_dir() -> Option<PathBuf> {
        std::env::var_os("HOI4_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
    }

    #[test]
    fn real_equipment_db_loads_and_tank_chassis_is_satisfiable() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run real equipment test");
            return;
        };
        let db = load_equipment_db(&dir).unwrap();
        assert!(db.modules.len() > 100, "modules: {}", db.modules.len());
        assert!(db.archetypes.len() > 100, "archetypes: {}", db.archetypes.len());
        let chassis = db.archetypes.get("light_tank_chassis").expect("light_tank_chassis");
        assert_eq!(chassis.kind(), DesignerKind::Tank);
        assert!(chassis.is_archetype);
        let slots = db.slots_for("light_tank_chassis");
        assert!(slots.len() >= 8, "slots: {}", slots.len());
        let mut design = EquipmentDesign::new("light_tank_chassis");
        for slot in slots.iter().filter(|s| s.required) {
            let m = db
                .modules_for_slot(slot)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("no module for required slot {}", slot.name));
            design.mount(&db, &slot.name, &m.name).unwrap();
        }
        let stats = design.compute(&db).unwrap();
        assert!(stats.stats.get("build_cost_ic").copied().unwrap_or(0.0) > 0.0);
        assert!(stats.xp_cost > 0.0);
    }

    #[test]
    fn real_gasoline_engine_stats() {
        let Some(dir) = game_dir() else { return };
        let db = load_equipment_db(&dir).unwrap();
        let m = db.modules.get("tank_gasoline_engine").expect("tank_gasoline_engine");
        assert_eq!(m.category.as_deref(), Some("tank_engine_type"));
        assert_eq!(m.add_stats["maximum_speed"], 0.5);
        assert_eq!(m.multiply_stats["maximum_speed"], 0.15);
    }

    fn fill_required(db: &EquipmentDb, design: &mut EquipmentDesign) {
        for slot in db.slots_for(&design.archetype) {
            if !slot.required || design.modules.contains_key(&slot.name) {
                continue;
            }
            let m = db
                .modules_for_slot(&slot)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("no module for required slot {}", slot.name));
            design.mount(db, &slot.name, &m.name).unwrap();
        }
    }

    #[test]
    fn real_1936_fighter_design() {
        let Some(dir) = game_dir() else { return };
        let db = load_equipment_db(&dir).unwrap();
        let mut d = EquipmentDesign::with_defaults(&db, "small_plane_airframe_1");
        fill_required(&db, &mut d);
        let s = d.compute(&db).unwrap();
        // Base 1936 airframe values from plane_airframes.txt:230-250.
        assert_eq!(db.base_stats_for("small_plane_airframe_1")["air_agility"], 40.0);
        assert!(s.stats["maximum_speed"] >= 425.0, "speed {:?}", s.stats.get("maximum_speed"));
        assert!(s.stats["air_agility"] > 0.0);
        assert!(s.stats["build_cost_ic"] >= 5.0);
        assert!(s.resources.get("aluminium").copied().unwrap_or(0) >= 3);
    }

    #[test]
    fn real_1936_destroyer_hull_defaults() {
        let Some(dir) = game_dir() else { return };
        let db = load_equipment_db(&dir).unwrap();
        let mut d = EquipmentDesign::with_defaults(&db, "ship_hull_light_2");
        fill_required(&db, &mut d);
        let s = d.compute(&db).unwrap();
        // ship_hull_light.txt:157-218
        assert!(s.stats["max_strength"] >= 40.0);
        assert!(s.stats["sub_detection"] >= 3.0);
        assert!(s.stats["build_cost_ic"] >= 500.0);
        assert!(s.resources.get("steel").copied().unwrap_or(0) >= 2);
        assert!(d.modules.contains_key("fixed_ship_engine_slot"));
    }

    #[test]
    fn real_tank_chassis_module_add_multiplier() {
        let Some(dir) = game_dir() else { return };
        let db = load_equipment_db(&dir).unwrap();
        // tank_chassis.txt: light_tank_chassis_2 has soft_attack = 0.05.
        let m = db.module_add_multipliers_for("light_tank_chassis_2");
        assert_eq!(m.get("soft_attack").copied(), Some(0.05));
        let mut d = EquipmentDesign::new("light_tank_chassis_2");
        fill_required(&db, &mut d);
        let s = d.compute(&db).unwrap();
        assert!(s.stats["build_cost_ic"] > 2.7);
    }
}
