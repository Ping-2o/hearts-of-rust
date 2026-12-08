//! Live per-country modifier aggregation & peacetime economy formulas.
//!
//! All formulas are grounded in binary evidence (`hoi4` Mach-O x86_64,
//! SHA-256 `5911cc…dea1`, BN 6.0.10601) and shipped game data:
//!
//! * **Daily PP** (`CPoliticalStatus::GetDailyPoliticalPowerGain` @
//!   `0x1012eb190`, `AddPoliticalPower` @ `0x1012ec940`, `00_defines.lua:723`):
//!   `net = (BASE_POLITICAL_POWER_INCREASE + political_power_gain) * (1.0 + political_power_factor) - political_power_cost - focus_cost`,
//!   clamped on accumulation to `[POLITICAL_POWER_LOWER_CAP (-500), POLITICAL_POWER_UPPER_CAP (2000)]`.
//! * **Stability & War Support scaling** (`CCountry::CalcModifier` @ `0x101113a50`,
//!   stability pass `0x101132aa0`, war-support pass `0x101132840`,
//!   `common/modifiers/00_static_modifiers.txt:326-358`):
//!   above `DEFAULT_STABILITY (0.5)`: `stability_good_modifier * ((stab - 0.5) / 0.5)`;
//!   below `0.5`: `stability_bad_modifier * ((0.5 - stab) / 0.5)`;
//!   same split around `DEFAULT_WAR_SUPPORT (0.5)` for war support, plus
//!   `war_support_during_war * (1.0 - ws)` when at war.
//! * **Consumer Goods** (`0x10138bcd0` + leaf multiplier `0x10138c800`,
//!   `00_defines.lua:676-677`):
//!   `ratio = clamp(consumer_goods_expected_value * Π(1.0 + leaf_cg_factor), MIN_CG_PERCENT (0.10), 1.0)`,
//!   `cg_civ = min(total_civ, max(MIN_CG_VALUE (1), floor((total_civ + total_mil) * ratio)))`
//!   (0 when `total_civ == 0` or `total_civ + total_mil == 0`).
//! * **Manpower** (`00_defines.lua:337-338` `LOCAL_MANPOWER_ACCESSIBLE_NON_CORE_FACTOR = 0.02`):
//!   `rate = max(0, conscription * (1.0 + conscription_factor))`,
//!   `recruitable = floor(core * rate + noncore * clamp(0.02 + non_core_manpower, 0, 1) * rate)`.
//! * **Research / Production / Construction** (`00_defines.lua:635,636,715`,
//!   `sub_1015b98a0`, `sub_10133f730`, `sub_10133d860`):
//!   `research_speed_mult = max(0.1, 1.0 + research_speed_factor)`,
//!   `production_efficiency_cap = clamp(0.50 + production_factory_max_efficiency_factor, 0.10, 1.0)`,
//!   `production_efficiency_growth = max(0.0, 0.01 * (1.0 + production_factory_efficiency_gain_factor))`,
//!   `factory_output_mult = max(0.1, 1.0 + industrial_capacity_factory)`,
//!   `construction_speed_mult = max(0.1, 1.0 + production_speed_buildings_factor)`.

use crate::{par_map_indexed, ro_text, sorted_txt, text_doc, OobKind, World};
use cw_modifier::{ComposedFamilies, ModifierSet, Registry};
use cw_parser::model::Doc;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Law slots where only a single active law applies (last-added wins,
/// default law fills the slot when absent).
const LAW_SLOTS: &[&str] = &["economy", "mobilization_laws", "trade_laws"];

/// Economy-related defines from `common/defines/00_defines.lua`.
#[derive(Clone, Debug)]
pub struct EconomyDefines {
    /// `NPolitics.BASE_POLITICAL_POWER_INCREASE` (shipped: 2.0).
    pub base_political_power_increase: f64,
    /// `NCountry.POLITICAL_POWER_LOWER_CAP` (shipped: -500.0).
    pub political_power_lower_cap: f64,
    /// `NCountry.POLITICAL_POWER_UPPER_CAP` (shipped: 2000.0).
    pub political_power_upper_cap: f64,
    /// `NCountry.DEFAULT_STABILITY` (shipped: 0.5).
    pub default_stability: f64,
    /// `NCountry.DEFAULT_WAR_SUPPORT` (shipped: 0.5).
    pub default_war_support: f64,
    /// `NCountry.LOCAL_MANPOWER_ACCESSIBLE_NON_CORE_FACTOR` (shipped: 0.02).
    pub non_core_manpower_factor: f64,
    /// `NCountry.MAX_NON_CORE_MANPOWER_FACTOR` (shipped: 1.0).
    pub max_non_core_manpower_factor: f64,
    /// `NProduction.MINIMUM_NUMBER_OF_FACTORIES_TAKEN_BY_CONSUMER_GOODS_PERCENT` (shipped: 0.10).
    pub min_cg_percent: f64,
    /// `NProduction.MINIMUM_NUMBER_OF_FACTORIES_TAKEN_BY_CONSUMER_GOODS_VALUE` (shipped: 1).
    pub min_cg_value: u32,
    /// `NTechnology.MIN_RESEARCH_SPEED` (shipped: 0.10).
    pub min_research_speed: f64,
    /// `NProduction.BASE_FACTORY_MAX_EFFICIENCY_FACTOR / 100` (shipped: 0.50).
    pub base_factory_max_efficiency: f64,
    /// `NProduction.BASE_FACTORY_EFFICIENCY_GAIN / 100` (shipped: 0.01).
    pub base_factory_efficiency_gain: f64,
    /// `gain_focus.political_power_cost` (shipped: 1.0).
    pub focus_pp_cost: f64,
}

impl Default for EconomyDefines {
    fn default() -> Self {
        Self {
            base_political_power_increase: 2.0,
            political_power_lower_cap: -500.0,
            political_power_upper_cap: 2000.0,
            default_stability: 0.5,
            default_war_support: 0.5,
            non_core_manpower_factor: 0.02,
            max_non_core_manpower_factor: 1.0,
            min_cg_percent: 0.10,
            min_cg_value: 1,
            min_research_speed: 0.10,
            base_factory_max_efficiency: 0.50,
            base_factory_efficiency_gain: 0.01,
            focus_pp_cost: 1.0,
        }
    }
}

/// Parsed modifier payload of one idea (`common/ideas/*.txt`).
#[derive(Clone, Debug, Default)]
pub struct IdeaModifiers {
    pub id: String,
    pub slot: String,
    pub modifiers: Vec<(String, f64)>,
    pub traits: Vec<String>,
    pub is_default: bool,
    pub allowed_always_no: bool,
}

/// Dynamic modifier entry: either a numeric literal or a country variable name.
#[derive(Clone, Debug)]
pub enum DynamicValue {
    Const(f64),
    Var(String),
}

/// All static databases required to evaluate country modifiers & economy.
pub struct EconomyDb {
    pub registry: Registry,
    pub composed: ComposedFamilies,
    pub defines: EconomyDefines,
    /// lowercased idea id -> parsed modifiers
    pub ideas: BTreeMap<String, IdeaModifiers>,
    /// law slot -> default idea id (lowercased)
    pub default_laws: BTreeMap<String, String>,
    /// static modifier name -> (modifier_name, value)
    pub static_modifiers: BTreeMap<String, Vec<(String, f64)>>,
    /// lowercased tech id -> (modifier_name, value)
    pub tech_modifiers: BTreeMap<String, Vec<(String, f64)>>,
    /// lowercased ideology group -> (modifier_name, value)
    pub ideology_modifiers: BTreeMap<String, Vec<(String, f64)>>,
    /// lowercased sub-ideology -> ideology group (e.g. `nazism` -> `fascism`)
    pub sub_ideology_group: BTreeMap<String, String>,
    /// lowercased country_leader trait -> (modifier_name, value)
    pub leader_trait_modifiers: BTreeMap<String, Vec<(String, f64)>>,
    /// lowercased dynamic modifier id -> (modifier_name, Const | Var)
    pub dynamic_modifiers: BTreeMap<String, Vec<(String, DynamicValue)>>,
}

/// Live peacetime economy snapshot for a single country.
#[derive(Clone, Debug, Default)]
pub struct CountryEconomySummary {
    pub modifiers: ModifierSet,
    pub pp_daily_base: f32,
    pub pp_daily_net: f32,
    pub pp_focus_cost: f32,
    pub manpower_core: i64,
    pub manpower_noncore: i64,
    pub conscription_rate: f32,
    pub recruitable_manpower: i64,
    pub available_manpower: i64,
    pub total_civ: u32,
    pub total_mil: u32,
    pub total_dock: u32,
    pub consumer_goods_ratio: f32,
    pub consumer_goods_civ: u32,
    pub available_civ: u32,
    pub research_speed_mult: f32,
    pub production_efficiency_cap: f32,
    pub production_efficiency_growth: f32,
    pub factory_output_mult: f32,
    pub construction_speed_mult: f32,
    /// `(source_name, modifier_name, value)` entries for UI tooltips.
    pub breakdown: Vec<(String, String, f32)>,
}

impl EconomyDb {
    /// Built-in defaults (defines from `00_defines.lua` + stability/war-support
    /// static modifiers from `00_static_modifiers.txt`) for synthetic worlds.
    pub fn builtin_defaults() -> Self {
        let mut static_modifiers = BTreeMap::new();
        static_modifiers.insert(
            "stability_good_modifier".to_string(),
            vec![
                ("industrial_capacity_factory".into(), 0.20),
                ("industrial_capacity_dockyard".into(), 0.20),
                ("consumer_goods_factor".into(), -0.20),
                ("political_power_factor".into(), 0.10),
            ],
        );
        static_modifiers.insert(
            "stability_bad_modifier".to_string(),
            vec![
                ("industrial_capacity_factory".into(), -0.50),
                ("industrial_capacity_dockyard".into(), -0.50),
                ("political_power_factor".into(), -0.20),
            ],
        );
        static_modifiers.insert(
            "war_support_good_modifier".to_string(),
            vec![
                ("mobilization_speed".into(), 0.30),
                ("army_core_attack_factor".into(), 0.10),
                ("army_core_defence_factor".into(), 0.10),
                ("command_power_gain_mult".into(), 0.50),
            ],
        );
        static_modifiers.insert(
            "war_support_bad_modifier".to_string(),
            vec![
                ("mobilization_speed".into(), -0.50),
                ("command_power_gain_mult".into(), -0.95),
                ("surrender_limit".into(), -0.30),
            ],
        );
        static_modifiers.insert(
            "war_support_during_war".to_string(),
            vec![("stability_factor".into(), -0.30)],
        );
        static_modifiers.insert(
            "gain_focus".to_string(),
            vec![("political_power_cost".into(), 1.0)],
        );
        Self {
            registry: Registry::new(),
            composed: ComposedFamilies::default(),
            defines: EconomyDefines::default(),
            ideas: BTreeMap::new(),
            default_laws: BTreeMap::new(),
            static_modifiers,
            tech_modifiers: BTreeMap::new(),
            ideology_modifiers: BTreeMap::new(),
            sub_ideology_group: BTreeMap::new(),
            leader_trait_modifiers: BTreeMap::new(),
            dynamic_modifiers: BTreeMap::new(),
        }
    }

    /// Load all modifier/economy databases from a HOI4 game directory.
    pub fn load(game_dir: &Path) -> Result<Self, String> {
        let mut db = Self::builtin_defaults();
        let common = game_dir.join("common");
        let mod_defs = common.join("modifier_definitions");
        if mod_defs.is_dir() {
            let _ = db.registry.load_modifier_definitions(&mod_defs);
        }
        if let Ok(fam) = ComposedFamilies::load(game_dir) {
            db.composed = fam;
        }
        load_defines_overrides(&common.join("defines"), &mut db.defines);
        load_static_modifiers(&common.join("modifiers"), &mut db);
        load_ideas_modifiers(&common.join("ideas"), &mut db)?;
        load_tech_modifiers(&common.join("technologies"), &mut db)?;
        load_ideologies(&common.join("ideologies"), &mut db)?;
        load_leader_traits(&common.join("country_leader"), &mut db)?;
        load_dynamic_modifiers(&common.join("dynamic_modifiers"), &mut db)?;
        Ok(db)
    }
}

fn econ_cache() -> &'static Mutex<HashMap<PathBuf, Arc<EconomyDb>>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<EconomyDb>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn builtin_arc() -> Arc<EconomyDb> {
    static BUILTIN: OnceLock<Arc<EconomyDb>> = OnceLock::new();
    Arc::clone(BUILTIN.get_or_init(|| Arc::new(EconomyDb::builtin_defaults())))
}

/// Return the cached [`EconomyDb`] for `world.game_dir` (or built-in defaults
/// when `world.game_dir` is empty / synthetic).
pub fn economy_db_for_world(world: &World) -> Arc<EconomyDb> {
    if world.game_dir.as_os_str().is_empty() {
        return builtin_arc();
    }
    let key = world.game_dir.clone();
    if let Ok(guard) = econ_cache().lock() {
        if let Some(db) = guard.get(&key) {
            return Arc::clone(db);
        }
    }
    let loaded = match EconomyDb::load(&key) {
        Ok(db) => Arc::new(db),
        Err(_) => return builtin_arc(),
    };
    if let Ok(mut guard) = econ_cache().lock() {
        guard.entry(key).or_insert_with(|| Arc::clone(&loaded));
    }
    loaded
}

fn scalar_f64(doc: &Doc, idx: u32) -> Option<f64> {
    if doc.is_container(idx) {
        return None;
    }
    if let Some(s) = doc.val_str(idx) {
        return s.parse::<f64>().ok();
    }
    match doc.decode(idx) {
        cw_parser::Val::F32(f) | cw_parser::Val::F64(f) => Some(f),
        cw_parser::Val::I32(i) => Some(i as f64),
        cw_parser::Val::U32(u) => Some(u as f64),
        cw_parser::Val::I64(i) => Some(i as f64),
        cw_parser::Val::U64(u) => Some(u as f64),
        cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) => s.parse::<f64>().ok(),
        _ => None,
    }
}

fn load_defines_overrides(dir: &Path, def: &mut EconomyDefines) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "lua"))
        .collect();
    files.sort();
    for path in files {
        let Ok(src) = std::fs::read_to_string(&path) else { continue };
        for line in src.lines() {
            let code = line.split("--").next().unwrap_or("").trim();
            let Some((k, v)) = code.split_once('=') else { continue };
            let key = k.trim();
            let raw = v.trim().trim_end_matches(',').trim();
            let Ok(num) = raw.parse::<f64>() else { continue };
            match key {
                "BASE_POLITICAL_POWER_INCREASE" => def.base_political_power_increase = num,
                "POLITICAL_POWER_LOWER_CAP" => def.political_power_lower_cap = num,
                "POLITICAL_POWER_UPPER_CAP" => def.political_power_upper_cap = num,
                "DEFAULT_STABILITY" => def.default_stability = num,
                "DEFAULT_WAR_SUPPORT" => def.default_war_support = num,
                "LOCAL_MANPOWER_ACCESSIBLE_NON_CORE_FACTOR" => def.non_core_manpower_factor = num,
                "MAX_NON_CORE_MANPOWER_FACTOR" => def.max_non_core_manpower_factor = num,
                "MINIMUM_NUMBER_OF_FACTORIES_TAKEN_BY_CONSUMER_GOODS_PERCENT" => {
                    def.min_cg_percent = num
                }
                "MINIMUM_NUMBER_OF_FACTORIES_TAKEN_BY_CONSUMER_GOODS_VALUE" => {
                    def.min_cg_value = num.max(0.0) as u32
                }
                "MIN_RESEARCH_SPEED" => def.min_research_speed = num,
                "BASE_FACTORY_MAX_EFFICIENCY_FACTOR" => def.base_factory_max_efficiency = num / 100.0,
                "BASE_FACTORY_EFFICIENCY_GAIN" => def.base_factory_efficiency_gain = num / 100.0,
                _ => {}
            }
        }
    }
}

fn load_static_modifiers(dir: &Path, db: &mut EconomyDb) {
    if !dir.is_dir() {
        return;
    }
    for path in sorted_txt(dir) {
        let Ok(doc) = text_doc(&path) else { continue };
        for m in doc.members_ro(0) {
            let Some(name) = m.key else { continue };
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut entries = Vec::new();
            for sub in doc.members_ro(m.idx) {
                let Some(k) = sub.key else { continue };
                if let Some(v) = scalar_f64(&doc, sub.idx) {
                    entries.push((k.to_ascii_lowercase(), v));
                }
            }
            if name.eq_ignore_ascii_case("gain_focus") {
                if let Some((_, cost)) = entries.iter().find(|(k, _)| k == "political_power_cost") {
                    db.defines.focus_pp_cost = *cost;
                }
            }
            db.static_modifiers.insert(name.to_ascii_lowercase(), entries);
        }
    }
}

fn extract_modifier_pairs(doc: &Doc, idx: u32, out: &mut Vec<(String, f64)>) {
    for sub in doc.members_ro(idx) {
        let Some(k) = sub.key else { continue };
        if k.eq_ignore_ascii_case("hidden_modifier") && doc.is_container(sub.idx) {
            extract_modifier_pairs(doc, sub.idx, out);
        } else if let Some(v) = scalar_f64(doc, sub.idx) {
            out.push((k.to_ascii_lowercase(), v));
        }
    }
}

fn block_is_always_no(doc: &Doc, idx: u32) -> bool {
    let mut found = false;
    for sub in doc.members_ro(idx) {
        let Some(k) = sub.key else { return false };
        if !k.eq_ignore_ascii_case("always") {
            return false;
        }
        let val = ro_text(doc, sub.idx).unwrap_or_default();
        if val.eq_ignore_ascii_case("no") {
            found = true;
        } else {
            return false;
        }
    }
    found
}

fn load_ideas_modifiers(dir: &Path, db: &mut EconomyDb) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let files = sorted_txt(dir);
    let parsed = par_map_indexed(&files, |_i, path| -> Result<Vec<IdeaModifiers>, String> {
        let doc = text_doc(path).map_err(|e| e.0)?;
        let mut out = Vec::new();
        for outer in doc.members_ro(0) {
            if !outer.key.map_or(false, |k| k.eq_ignore_ascii_case("ideas")) {
                continue;
            }
            if !doc.is_container(outer.idx) {
                continue;
            }
            for slot in doc.members_ro(outer.idx) {
                let Some(slot_name) = slot.key else { continue };
                if !doc.is_container(slot.idx) {
                    continue;
                }
                let slot_l = slot_name.to_ascii_lowercase();
                for idea_m in doc.members_ro(slot.idx) {
                    let Some(idea_name) = idea_m.key else { continue };
                    if !doc.is_container(idea_m.idx) {
                        continue;
                    }
                    let mut entry = IdeaModifiers {
                        id: idea_name.to_string(),
                        slot: slot_l.clone(),
                        ..Default::default()
                    };
                    for f in doc.members_ro(idea_m.idx) {
                        let Some(k) = f.key else { continue };
                        if k.eq_ignore_ascii_case("modifier") && doc.is_container(f.idx) {
                            extract_modifier_pairs(&doc, f.idx, &mut entry.modifiers);
                        } else if k.eq_ignore_ascii_case("hidden_modifier") && doc.is_container(f.idx)
                        {
                            extract_modifier_pairs(&doc, f.idx, &mut entry.modifiers);
                        } else if k.eq_ignore_ascii_case("traits") && doc.is_container(f.idx) {
                            for t in doc.members_ro(f.idx) {
                                if t.key.is_none() {
                                    if let Some(s) = ro_text(&doc, t.idx) {
                                        entry.traits.push(s.to_ascii_lowercase());
                                    }
                                }
                            }
                        } else if k.eq_ignore_ascii_case("default") {
                            entry.is_default = crate::ro_flag_yes(&doc, f.idx).unwrap_or(false);
                        } else if k.eq_ignore_ascii_case("allowed") && doc.is_container(f.idx) {
                            entry.allowed_always_no = block_is_always_no(&doc, f.idx);
                        }
                    }
                    out.push(entry);
                }
            }
        }
        Ok(out)
    })?;
    for batch in parsed {
        for entry in batch {
            let key = entry.id.to_ascii_lowercase();
            if entry.is_default
                && !entry.allowed_always_no
                && LAW_SLOTS.contains(&entry.slot.as_str())
            {
                db.default_laws.entry(entry.slot.clone()).or_insert_with(|| key.clone());
            }
            db.ideas.insert(key, entry);
        }
    }
    Ok(())
}

fn load_tech_modifiers(dir: &Path, db: &mut EconomyDb) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let files = sorted_txt(dir);
    let parsed = par_map_indexed(&files, |_i, path| -> Result<Vec<(String, Vec<(String, f64)>)>, String> {
        let doc = text_doc(path).map_err(|e| e.0)?;
        let mut out = Vec::new();
        for outer in doc.members_ro(0) {
            if !outer.key.map_or(false, |k| k.eq_ignore_ascii_case("technologies")) {
                continue;
            }
            if !doc.is_container(outer.idx) {
                continue;
            }
            for tm in doc.members_ro(outer.idx) {
                let Some(id) = tm.key else { continue };
                if !doc.is_container(tm.idx) {
                    continue;
                }
                let mut pairs = Vec::new();
                for f in doc.members_ro(tm.idx) {
                    let Some(k) = f.key else { continue };
                    let kl = k.to_ascii_lowercase();
                    if matches!(
                        kl.as_str(),
                        "research_cost" | "start_year" | "xp_research_cost" | "xp_boost_cost"
                    ) {
                        continue;
                    }
                    if let Some(v) = scalar_f64(&doc, f.idx) {
                        pairs.push((kl, v));
                    }
                }
                if !pairs.is_empty() {
                    out.push((id.to_ascii_lowercase(), pairs));
                }
            }
        }
        Ok(out)
    })?;
    for batch in parsed {
        for (id, pairs) in batch {
            let filtered: Vec<(String, f64)> = pairs
                .into_iter()
                .filter(|(k, _)| db.registry.resolve(k, &db.composed).is_some())
                .collect();
            if !filtered.is_empty() {
                db.tech_modifiers.insert(id, filtered);
            }
        }
    }
    Ok(())
}

fn load_ideologies(dir: &Path, db: &mut EconomyDb) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for path in sorted_txt(dir) {
        let doc = text_doc(&path).map_err(|e| e.0)?;
        for outer in doc.members_ro(0) {
            if !outer.key.map_or(false, |k| k.eq_ignore_ascii_case("ideologies")) {
                continue;
            }
            if !doc.is_container(outer.idx) {
                continue;
            }
            for grp in doc.members_ro(outer.idx) {
                let Some(group_name) = grp.key else { continue };
                if !doc.is_container(grp.idx) {
                    continue;
                }
                let group_l = group_name.to_ascii_lowercase();
                db.sub_ideology_group.insert(group_l.clone(), group_l.clone());
                let mut mods = Vec::new();
                for f in doc.members_ro(grp.idx) {
                    let Some(k) = f.key else { continue };
                    if k.eq_ignore_ascii_case("modifiers") && doc.is_container(f.idx) {
                        extract_modifier_pairs(&doc, f.idx, &mut mods);
                    } else if k.eq_ignore_ascii_case("types") && doc.is_container(f.idx) {
                        for sub in doc.members_ro(f.idx) {
                            if let Some(sub_name) = sub.key {
                                db.sub_ideology_group
                                    .insert(sub_name.to_ascii_lowercase(), group_l.clone());
                            }
                        }
                    }
                }
                if !mods.is_empty() {
                    db.ideology_modifiers.insert(group_l, mods);
                }
            }
        }
    }
    Ok(())
}

fn load_leader_traits(dir: &Path, db: &mut EconomyDb) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let files = sorted_txt(dir);
    let parsed = par_map_indexed(&files, |_i, path| -> Result<Vec<(String, Vec<(String, f64)>)>, String> {
        let doc = text_doc(path).map_err(|e| e.0)?;
        let mut out = Vec::new();
        for outer in doc.members_ro(0) {
            if !outer.key.map_or(false, |k| k.eq_ignore_ascii_case("leader_traits")) {
                continue;
            }
            if !doc.is_container(outer.idx) {
                continue;
            }
            for tr in doc.members_ro(outer.idx) {
                let Some(name) = tr.key else { continue };
                if !doc.is_container(tr.idx) {
                    continue;
                }
                let mut pairs = Vec::new();
                extract_modifier_pairs(&doc, tr.idx, &mut pairs);
                if !pairs.is_empty() {
                    out.push((name.to_ascii_lowercase(), pairs));
                }
            }
        }
        Ok(out)
    })?;
    for batch in parsed {
        for (name, pairs) in batch {
            let filtered: Vec<(String, f64)> = pairs
                .into_iter()
                .filter(|(k, _)| db.registry.resolve(k, &db.composed).is_some())
                .collect();
            if !filtered.is_empty() {
                db.leader_trait_modifiers.insert(name, filtered);
            }
        }
    }
    Ok(())
}

fn load_dynamic_modifiers(dir: &Path, db: &mut EconomyDb) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    for path in sorted_txt(dir) {
        let doc = text_doc(&path).map_err(|e| e.0)?;
        for dm in doc.members_ro(0) {
            let Some(name) = dm.key else { continue };
            if !doc.is_container(dm.idx) {
                continue;
            }
            let mut entries = Vec::new();
            for f in doc.members_ro(dm.idx) {
                let Some(k) = f.key else { continue };
                let kl = k.to_ascii_lowercase();
                if doc.is_container(f.idx)
                    || matches!(kl.as_str(), "icon" | "custom_modifier_tooltip")
                {
                    continue;
                }
                if db.registry.resolve(&kl, &db.composed).is_none() {
                    continue;
                }
                if let Some(v) = scalar_f64(&doc, f.idx) {
                    entries.push((kl, DynamicValue::Const(v)));
                } else if let Some(var) = ro_text(&doc, f.idx) {
                    entries.push((kl, DynamicValue::Var(crate::exec::vkey(&var))));
                }
            }
            if !entries.is_empty() {
                db.dynamic_modifiers.insert(name.to_ascii_lowercase(), entries);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Modifier aggregation & economy computation
// ---------------------------------------------------------------------------

struct Aggregated {
    set: ModifierSet,
    breakdown: Vec<(String, String, f32)>,
    /// Multiplicative product of leaf `consumer_goods_factor` sources
    /// (`sub_10138c800`: Π (1.0 + leaf_cg_factor)).
    cg_factor_mult: f64,
}

fn push_source(
    agg: &mut Aggregated,
    db: &EconomyDb,
    source: &str,
    pairs: &[(String, f64)],
    scale: f64,
) {
    if scale == 0.0 || !scale.is_finite() {
        return;
    }
    for (name, val) in pairs {
        let scaled = *val * scale;
        if scaled.abs() < 1e-9 || !scaled.is_finite() {
            continue;
        }
        if let Some(tid) = db.registry.type_of_ci(name) {
            agg.set.add_f64(tid, scaled);
            let canonical = db.registry.name_of(tid).unwrap_or(name.as_str());
            agg.breakdown.push((source.to_string(), canonical.to_string(), scaled as f32));
            if canonical == "consumer_goods_factor" {
                // sub_10138c800 multiplies the accumulator by (1 + leaf)
                // once per leaf modifier entry (not once per source).
                agg.cg_factor_mult *= (1.0 + scaled).max(0.0);
            }
        }
    }
}

fn aggregate_country(world: &World, tag: &str, db: &EconomyDb) -> Aggregated {
    let mut agg = Aggregated {
        set: ModifierSet::default(),
        breakdown: Vec::new(),
        cg_factor_mult: 1.0,
    };
    let tag_u = tag.to_ascii_uppercase();
    let Some(country) = world.countries.get(&tag_u) else {
        return agg;
    };
    let Some(st) = country.state.as_ref() else {
        return agg;
    };

    // 1. Active national spirits / laws / advisors (`country.state.ideas`).
    // Mutually-exclusive law slots use last-added wins; missing law slots
    // receive the database's `default = yes` law (e.g. civilian_economy,
    // volunteer_only, export_focus).
    let mut active_laws: BTreeMap<&str, String> = BTreeMap::new();
    let mut non_law_ideas: Vec<String> = Vec::new();
    for raw_id in &st.ideas {
        let id_l = raw_id.to_ascii_lowercase();
        if let Some(idea) = db.ideas.get(&id_l) {
            if let Some(&slot) = LAW_SLOTS.iter().find(|&&s| s == idea.slot) {
                active_laws.insert(slot, id_l);
                continue;
            }
        }
        if !non_law_ideas.contains(&id_l) {
            non_law_ideas.push(id_l);
        }
    }
    for &slot in LAW_SLOTS {
        if !active_laws.contains_key(slot) {
            if let Some(def_id) = db.default_laws.get(slot) {
                active_laws.insert(slot, def_id.clone());
            }
        }
    }
    for id_l in active_laws.values().chain(non_law_ideas.iter()) {
        if let Some(idea) = db.ideas.get(id_l) {
            let src = format!("idea:{}", idea.id);
            push_source(&mut agg, db, &src, &idea.modifiers, 1.0);
            for tr in &idea.traits {
                if let Some(tmods) = db.leader_trait_modifiers.get(tr) {
                    let tsrc = format!("idea_trait:{}:{}", idea.id, tr);
                    push_source(&mut agg, db, &tsrc, tmods, 1.0);
                }
            }
        }
    }

    // 1b. Active dynamic modifiers (`st.dynamic_modifiers` resolved via `st.variables`).
    for dm_name in &st.dynamic_modifiers {
        let key = dm_name.to_ascii_lowercase();
        if let Some(entries) = db.dynamic_modifiers.get(&key) {
            let mut resolved = Vec::new();
            for (mname, dv) in entries {
                let v = match dv {
                    DynamicValue::Const(c) => *c,
                    DynamicValue::Var(var) => st.variables.get(var).copied().unwrap_or(0.0),
                };
                if v.abs() >= 1e-9 {
                    resolved.push((mname.clone(), v));
                }
            }
            if !resolved.is_empty() {
                let src = format!("dynamic:{dm_name}");
                push_source(&mut agg, db, &src, &resolved, 1.0);
            }
        }
    }

    // 1c. Ruling country leader traits (matching `st.politics.ruling_party`).
    if let Some(ruling) = st.politics.as_ref().map(|p| p.ruling_party.to_ascii_lowercase()) {
        let mut leader_traits: Option<(String, Vec<String>)> = None;
        for ch_id in &st.roster {
            let Some(ch) = world.characters.get(ch_id) else { continue };
            for role in &ch.roles {
                if !role.kind.eq_ignore_ascii_case("country_leader") {
                    continue;
                }
                let matches = role
                    .ideology
                    .as_deref()
                    .map(|sub| {
                        let sub_l = sub.to_ascii_lowercase();
                        sub_l == ruling
                            || db.sub_ideology_group.get(&sub_l).map_or(false, |g| g == &ruling)
                    })
                    .unwrap_or(false);
                if matches {
                    leader_traits = Some((
                        ch.id.clone(),
                        role.traits.iter().map(|t| t.to_ascii_lowercase()).collect(),
                    ));
                    break;
                }
            }
            if leader_traits.is_some() {
                break;
            }
        }
        if leader_traits.is_none() {
            for l in &st.created_leaders {
                let matches = l
                    .ideology
                    .as_deref()
                    .map(|sub| {
                        let sub_l = sub.to_ascii_lowercase();
                        sub_l == ruling
                            || db.sub_ideology_group.get(&sub_l).map_or(false, |g| g == &ruling)
                    })
                    .unwrap_or(false);
                if matches {
                    leader_traits = Some((
                        l.name.clone().unwrap_or_else(|| "leader".to_string()),
                        l.traits.iter().map(|t| t.to_ascii_lowercase()).collect(),
                    ));
                    break;
                }
            }
        }
        if let Some((lname, traits)) = leader_traits {
            for tr in traits {
                if let Some(tmods) = db.leader_trait_modifiers.get(&tr) {
                    let src = format!("leader:{lname}:{tr}");
                    push_source(&mut agg, db, &src, tmods, 1.0);
                }
            }
        }
    }

    // 2. Stability & war support scaled static modifiers
    //    (binary-verified `sub_101132aa0` & `sub_101132840`).
    let def_stab = db.defines.default_stability;
    let stab = st.stability.unwrap_or(def_stab).clamp(0.0, 1.0);
    if def_stab > 0.0 {
        if stab > def_stab {
            let scale = (stab - def_stab) / def_stab;
            if let Some(mods) = db.static_modifiers.get("stability_good_modifier") {
                push_source(&mut agg, db, "stability_good_modifier", mods, scale);
            }
        } else if stab < def_stab {
            let scale = (def_stab - stab) / def_stab;
            if let Some(mods) = db.static_modifiers.get("stability_bad_modifier") {
                push_source(&mut agg, db, "stability_bad_modifier", mods, scale);
            }
        }
    }

    let def_ws = db.defines.default_war_support;
    let ws = st.war_support.unwrap_or(def_ws).clamp(0.0, 1.0);
    if def_ws > 0.0 {
        if ws > def_ws {
            let scale = (ws - def_ws) / def_ws;
            if let Some(mods) = db.static_modifiers.get("war_support_good_modifier") {
                push_source(&mut agg, db, "war_support_good_modifier", mods, scale);
            }
        } else if ws < def_ws {
            let scale = (def_ws - ws) / def_ws;
            if let Some(mods) = db.static_modifiers.get("war_support_bad_modifier") {
                push_source(&mut agg, db, "war_support_bad_modifier", mods, scale);
            }
        }
    }
    let at_war = !st.wars_with.is_empty() || !st.defensive_wars.is_empty();
    if at_war && ws < 1.0 {
        if let Some(mods) = db.static_modifiers.get("war_support_during_war") {
            push_source(&mut agg, db, "war_support_during_war", mods, 1.0 - ws);
        }
    }

    // 3. Completed technologies (`country.state.technologies` with level > 0).
    for (tech_id, &lvl) in &st.technologies {
        if lvl <= 0 {
            continue;
        }
        let key = tech_id.to_ascii_lowercase();
        if let Some(tmods) = db.tech_modifiers.get(&key) {
            let src = format!("tech:{tech_id}");
            push_source(&mut agg, db, &src, tmods, 1.0);
        }
    }

    // 4. Ruling ideology base modifiers.
    if let Some(pol) = st.politics.as_ref() {
        let key = pol.ruling_party.to_ascii_lowercase();
        if let Some(imods) = db.ideology_modifiers.get(&key) {
            let src = format!("ideology:{}", pol.ruling_party);
            push_source(&mut agg, db, &src, imods, 1.0);
        }
    }

    agg
}

fn fielded_army_manpower(world: &World, tag_u: &str) -> i64 {
    if world.subunits.is_empty() {
        return 0;
    }
    let Some(country) = world.countries.get(tag_u) else {
        return 0;
    };
    let exact_1936 = format!("{tag_u}_1936");
    let prefix_1936 = format!("{tag_u}_1936_");
    let oob = country
        .oobs
        .iter()
        .filter(|r| matches!(r.kind, OobKind::Army | OobKind::Legacy))
        .find_map(|r| world.oobs.get(&r.name).filter(|o| !o.divisions.is_empty()))
        .or_else(|| world.oobs.get(&exact_1936).filter(|o| !o.divisions.is_empty()))
        .or_else(|| {
            world
                .oobs
                .iter()
                .find(|(k, o)| k.starts_with(&prefix_1936) && !o.divisions.is_empty())
                .map(|(_, o)| o)
        });
    let Some(oob) = oob else {
        return 0;
    };
    let mut tpl_mp: HashMap<String, i64> = HashMap::new();
    for t in &oob.templates {
        let mp: i64 = t
            .regiments
            .iter()
            .chain(t.support.iter())
            .map(|s| world.subunits.get(&s.unit_type).and_then(|u| u.manpower).unwrap_or(0))
            .sum();
        tpl_mp.insert(t.name.to_ascii_lowercase(), mp);
    }
    oob.divisions
        .iter()
        .map(|d| tpl_mp.get(&d.template.to_ascii_lowercase()).copied().unwrap_or(0))
        .sum()
}

/// Aggregate all active modifiers for `tag` using the cached [`EconomyDb`]
/// for `world.game_dir`.
pub fn compute_country_modifiers(world: &World, tag: &str) -> ModifierSet {
    let db = economy_db_for_world(world);
    compute_country_modifiers_with_db(world, tag, &db)
}

/// Aggregate all active modifiers for `tag` using an explicit [`EconomyDb`].
pub fn compute_country_modifiers_with_db(
    world: &World,
    tag: &str,
    db: &EconomyDb,
) -> ModifierSet {
    aggregate_country(world, tag, db).set
}

/// Compute the live peacetime economy summary for `tag` using the cached
/// [`EconomyDb`] for `world.game_dir`.
pub fn compute_country_economy(world: &World, tag: &str) -> CountryEconomySummary {
    let db = economy_db_for_world(world);
    compute_country_economy_with_db(world, tag, &db)
}

/// Compute the live peacetime economy summary for `tag` using an explicit [`EconomyDb`].
pub fn compute_country_economy_with_db(
    world: &World,
    tag: &str,
    db: &EconomyDb,
) -> CountryEconomySummary {
    let tag_u = tag.to_ascii_uppercase();
    let mut agg = aggregate_country(world, &tag_u, db);
    let reg = &db.registry;
    let defs = &db.defines;

    let st = world.countries.get(&tag_u).and_then(|c| c.state.as_ref());

    // Political Power (CPoliticalStatus::GetDailyPoliticalPowerGain @ 0x1012eb190)
    let pp_daily_base = defs.base_political_power_increase;
    let pp_gain = agg.set.value_by_name("political_power_gain", reg);
    let pp_factor = agg.set.value_by_name("political_power_factor", reg);
    let pp_cost_mod = agg.set.value_by_name("political_power_cost", reg);
    let has_focus = st.map_or(false, |s| s.focus.is_some());
    let pp_focus_cost = if has_focus { defs.focus_pp_cost } else { 0.0 };
    if has_focus {
        agg.breakdown.push((
            "active_focus".to_string(),
            "political_power_cost".to_string(),
            pp_focus_cost as f32,
        ));
    }
    let pp_daily_net = (pp_daily_base + pp_gain) * (1.0 + pp_factor) - pp_cost_mod - pp_focus_cost;

    // Factories & manpower from owned states
    let mut total_civ = 0u32;
    let mut total_mil = 0u32;
    let mut total_dock = 0u32;
    let mut manpower_core = 0i64;
    let mut manpower_noncore = 0i64;
    for state in world.states.values() {
        let owned = state.owner.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&tag_u));
        if !owned {
            continue;
        }
        total_civ += state.buildings.get("industrial_complex").copied().unwrap_or(0).max(0) as u32;
        total_mil += state.buildings.get("arms_factory").copied().unwrap_or(0).max(0) as u32;
        total_dock += state.buildings.get("dockyard").copied().unwrap_or(0).max(0) as u32;
        if state.cores.iter().any(|c| c.eq_ignore_ascii_case(&tag_u)) {
            manpower_core += state.manpower.max(0);
        } else {
            manpower_noncore += state.manpower.max(0);
        }
    }

    // Consumer goods (sub_10138bcd0 + sub_10138c800 + 00_defines.lua:676-677)
    let cg_expected = agg.set.value_by_name("consumer_goods_expected_value", reg);
    let consumer_goods_ratio =
        (cg_expected * agg.cg_factor_mult).clamp(defs.min_cg_percent, 1.0);
    let total_ic = total_civ + total_mil;
    let consumer_goods_civ = if total_ic == 0 || total_civ == 0 {
        0
    } else {
        let floored = ((total_ic as f64) * consumer_goods_ratio).floor() as u32;
        floored.max(defs.min_cg_value).min(total_civ)
    };
    let available_civ = total_civ.saturating_sub(consumer_goods_civ);

    // Manpower (00_defines.lua:337-338)
    let conscription = agg.set.value_by_name("conscription", reg);
    let conscription_factor = agg.set.value_by_name("conscription_factor", reg);
    let conscription_rate = (conscription * (1.0 + conscription_factor)).max(0.0);
    let non_core_bonus = agg.set.value_by_name("non_core_manpower", reg);
    let non_core_mult =
        (defs.non_core_manpower_factor + non_core_bonus).clamp(0.0, defs.max_non_core_manpower_factor);
    let recruitable_manpower = ((manpower_core as f64) * conscription_rate
        + (manpower_noncore as f64) * non_core_mult * conscription_rate)
        .floor() as i64;
    let fielded = fielded_army_manpower(world, &tag_u);
    let available_manpower = (recruitable_manpower - fielded).max(0);

    // Research, production, construction multipliers
    let research_speed_mult =
        (1.0 + agg.set.value_by_name("research_speed_factor", reg)).max(defs.min_research_speed);
    let production_efficiency_cap = (defs.base_factory_max_efficiency
        + agg.set.value_by_name("production_factory_max_efficiency_factor", reg))
    .clamp(0.10, 1.0);
    let production_efficiency_growth = (defs.base_factory_efficiency_gain
        * (1.0 + agg.set.value_by_name("production_factory_efficiency_gain_factor", reg)))
    .max(0.0);
    let factory_output_mult =
        (1.0 + agg.set.value_by_name("industrial_capacity_factory", reg)).max(0.1);
    let construction_speed_mult =
        (1.0 + agg.set.value_by_name("production_speed_buildings_factor", reg)).max(0.1);

    CountryEconomySummary {
        modifiers: agg.set,
        pp_daily_base: pp_daily_base as f32,
        pp_daily_net: pp_daily_net as f32,
        pp_focus_cost: pp_focus_cost as f32,
        manpower_core,
        manpower_noncore,
        conscription_rate: conscription_rate as f32,
        recruitable_manpower,
        available_manpower,
        total_civ,
        total_mil,
        total_dock,
        consumer_goods_ratio: consumer_goods_ratio as f32,
        consumer_goods_civ,
        available_civ,
        research_speed_mult: research_speed_mult as f32,
        production_efficiency_cap: production_efficiency_cap as f32,
        production_efficiency_growth: production_efficiency_growth as f32,
        factory_output_mult: factory_output_mult as f32,
        construction_speed_mult: construction_speed_mult as f32,
        breakdown: agg.breakdown,
    }
}

/// Apply one day of peacetime economy updates (daily PP gain clamped to
/// `[POLITICAL_POWER_LOWER_CAP, POLITICAL_POWER_UPPER_CAP]`, binary-verified
/// at `CPoliticalStatus::AddPoliticalPower` `0x1012ec940`) and return the
/// computed [`CountryEconomySummary`].
pub fn apply_daily_economy(world: &mut World, tag: &str) -> CountryEconomySummary {
    let db = economy_db_for_world(world);
    apply_daily_economy_with_db(world, tag, &db)
}

/// Apply one day of economy updates using an explicit [`EconomyDb`].
pub fn apply_daily_economy_with_db(
    world: &mut World,
    tag: &str,
    db: &EconomyDb,
) -> CountryEconomySummary {
    let summary = compute_country_economy_with_db(world, tag, db);
    let tag_u = tag.to_ascii_uppercase();
    if let Some(st) = world.countries.get_mut(&tag_u).and_then(|c| c.state.as_mut()) {
        let next = (st.political_power + summary.pp_daily_net as f64)
            .clamp(db.defines.political_power_lower_cap, db.defines.political_power_upper_cap);
        st.political_power = next;
    }
    summary
}
