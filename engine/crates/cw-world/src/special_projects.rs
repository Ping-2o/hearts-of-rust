//! Special projects (Götterdämmerung) and their facilities, scientists,
//! breakthroughs and prototype rewards.
//!
//! Data sources:
//! * `common/special_projects/projects/*.txt` — project definitions.
//! * `common/special_projects/specialization/specializations.txt`.
//! * `common/special_projects/prototype_rewards/*.txt` — reward pools.
//! * `common/scientist_traits/*.txt` — scientist traits and modifiers.
//! * `common/script_constants/special_project_constants.txt` —
//!   `sp_complexity`, `sp_time.prototype`, `sp_progress`, …
//! * `common/buildings/00_buildings.txt` — facility buildings
//!   (`tags = { facility }`, `specialization = { … }`).
//!
//! Binary evidence: the special-project classes are stripped from the
//! Mach-O; the persisted equipment-variant command surface shared with
//! designer output is visible at 0x1010bda60 / 0x1010be110 (`hoi4.bndb`).

use crate::designers::txt_files;
use crate::{ro_text, text_doc, Doc, Error};
use std::collections::BTreeMap;
use std::path::Path;

/// A node in `common/script_constants/special_project_constants.txt`.
#[derive(Clone, Debug, PartialEq)]
pub enum SpValue {
    Num(f32),
    Text(String),
    Group(BTreeMap<String, SpValue>),
}

impl SpValue {
    /// Resolve a dotted script path such as
    /// `sp_time.prototype.medium` against the constants tree.
    pub fn resolve<'a>(&'a self, path: &str) -> Option<&'a SpValue> {
        let mut cur = self;
        for part in path.split('.') {
            match cur {
                SpValue::Group(g) => cur = g.get(part)?,
                _ => return None,
            }
        }
        Some(cur)
    }

    pub fn as_num(&self) -> Option<f32> {
        match self {
            SpValue::Num(n) => Some(*n),
            _ => None,
        }
    }
}

/// The whole constants tree (root is a group).
pub type SpConstants = BTreeMap<String, SpValue>;

/// Resolve a dotted path in the constants tree.
pub fn resolve_constant(constants: &SpConstants, path: &str) -> Option<f32> {
    let mut cur = constants.get(path.split('.').next()?)?;
    let rest: Vec<&str> = path.split('.').skip(1).collect();
    for part in rest {
        match cur {
            SpValue::Group(g) => cur = g.get(part)?,
            _ => return None,
        }
    }
    cur.as_num()
}

fn parse_constants_group(doc: &Doc, idx: u32) -> BTreeMap<String, SpValue> {
    let mut out = BTreeMap::new();
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        if k.eq_ignore_ascii_case("schema") {
            continue;
        }
        if doc.is_container(m.idx) {
            out.insert(k.to_owned(), SpValue::Group(parse_constants_group(doc, m.idx)));
        } else if let Some(n) = doc.val_num(m.idx) {
            out.insert(k.to_owned(), SpValue::Num(n as f32));
        } else if let Some(s) = ro_text(doc, m.idx) {
            out.insert(k.to_owned(), SpValue::Text(s));
        }
    }
    out
}

fn load_constants(game_dir: &Path) -> Result<SpConstants, Error> {
    let path = game_dir.join("common/script_constants/special_project_constants.txt");
    let doc = text_doc(&path)?;
    let mut out = BTreeMap::new();
    for m in doc.members_ro(0) {
        let Some(k) = m.key else { continue };
        if doc.is_container(m.idx) {
            out.insert(k.to_owned(), SpValue::Group(parse_constants_group(&doc, m.idx)));
        }
    }
    Ok(out)
}

/// A specialisation (`specialization_air`, …).
#[derive(Clone, Debug, Default)]
pub struct Specialization {
    pub name: String,
    pub color: Option<(u8, u8, u8)>,
    pub blueprint_image: Option<String>,
    pub program_background: Option<String>,
}

/// A scientist trait (`scientist_trait_genius`, …).
#[derive(Clone, Debug, Default)]
pub struct ScientistTrait {
    pub name: String,
    pub icon: Option<String>,
    pub modifier: BTreeMap<String, f32>,
}

/// One special-project definition.
#[derive(Clone, Debug, Default)]
pub struct SpecialProject {
    pub name: String,
    pub specialization: Option<String>,
    pub project_tags: Vec<String>,
    pub parents: Vec<String>,
    /// `special_project_type = aircraft` (advanced/weapons variants kept
    /// as the raw first token).
    pub type_: Option<String>,
    /// `breakthrough_cost = { specialization_air = 1 … }`.
    pub breakthrough_cost: BTreeMap<String, i64>,
    /// `resource_cost = { resources = { steel = 4 … } }`.
    pub resource_cost: BTreeMap<String, i64>,
    /// Raw enum paths, e.g. `sp_time.prototype.medium`.
    pub prototype_time: Option<String>,
    /// Raw enum paths, e.g. `sp_complexity.medium`.
    pub complexity: Option<String>,
    pub generic_rewards: Vec<String>,
    pub unique_rewards: Vec<String>,
}

impl SpecialProject {
    /// `(min, max)` iterations for this project's complexity.
    pub fn complexity_range(&self, constants: &SpConstants) -> Option<(f32, f32)> {
        let c = self.complexity.as_deref()?;
        let min = resolve_constant(constants, &format!("{c}.min"))?;
        let max = resolve_constant(constants, &format!("{c}.max"))?;
        Some((min, max))
    }

    /// Prototype iteration time in days.
    pub fn prototype_time_days(&self, constants: &SpConstants) -> Option<f32> {
        resolve_constant(constants, self.prototype_time.as_deref()?)
    }
}

/// A prototype reward pool entry.
#[derive(Clone, Debug, Default)]
pub struct PrototypeReward {
    pub name: String,
    pub fire_only_once: bool,
    pub threshold_min: i64,
    pub threshold_max: i64,
    pub weight_base: f32,
    pub option_tokens: Vec<String>,
}

/// A special-project facility building.
#[derive(Clone, Debug, Default)]
pub struct ProjectFacility {
    pub name: String,
    pub specializations: Vec<String>,
    pub base_cost: i64,
    pub per_level_extra_cost: i64,
    pub per_controlled_building_extra_cost: i64,
    pub level_cap_province: Option<i64>,
    pub level_cap_state: Option<i64>,
}

/// Everything loaded from the special-project scripts.
#[derive(Clone, Debug, Default)]
pub struct SpecialProjectDb {
    pub projects: BTreeMap<String, SpecialProject>,
    pub specializations: BTreeMap<String, Specialization>,
    pub scientist_traits: BTreeMap<String, ScientistTrait>,
    pub rewards: BTreeMap<String, PrototypeReward>,
    pub facilities: BTreeMap<String, ProjectFacility>,
    pub constants: SpConstants,
}

/// Load the special-project database from a game directory.
pub fn load_special_project_db(game_dir: &Path) -> Result<SpecialProjectDb, Error> {
    let mut db = SpecialProjectDb { constants: load_constants(game_dir)?, ..Default::default() };

    for file in txt_files(&game_dir.join("common/special_projects/projects"))? {
        let doc = text_doc(&file)?;
        for m in doc.members_ro(0) {
            let Some(name) = m.key else { continue };
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut p = SpecialProject { name: name.to_owned(), ..Default::default() };
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("specialization") {
                    p.specialization = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("special_project_type") {
                    p.type_ = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("prototype_time") {
                    p.prototype_time = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("complexity") {
                    p.complexity = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("project_tags") && doc.is_container(f.idx) {
                    p.project_tags = name_list(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("special_project_parent") && doc.is_container(f.idx) {
                    p.parents = name_list(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("generic_prototype_rewards") && doc.is_container(f.idx) {
                    p.generic_rewards = name_list(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("unique_prototype_rewards") && doc.is_container(f.idx) {
                    p.unique_rewards = name_list(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("breakthrough_cost") && doc.is_container(f.idx) {
                    for b in doc.members_ro(f.idx) {
                        if let (Some(s), Some(n)) = (b.key, doc.val_int(b.idx)) {
                            p.breakthrough_cost.insert(s.to_owned(), n);
                        }
                    }
                } else if k.eq_ignore_ascii_case("resource_cost") && doc.is_container(f.idx) {
                    for rc in doc.members_ro(f.idx) {
                        if rc.key.map(|x| x.eq_ignore_ascii_case("resources")).unwrap_or(false)
                            && doc.is_container(rc.idx)
                        {
                            for r in doc.members_ro(rc.idx) {
                                if let (Some(res), Some(n)) = (r.key, doc.val_int(r.idx)) {
                                    p.resource_cost.insert(res.to_owned(), n);
                                }
                            }
                        }
                    }
                }
            }
            db.projects.insert(name.to_owned(), p);
        }
    }

    for file in txt_files(&game_dir.join("common/special_projects/specialization"))? {
        let doc = text_doc(&file)?;
        for m in doc.members_ro(0) {
            let Some(name) = m.key else { continue };
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut s = Specialization { name: name.to_owned(), ..Default::default() };
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("blueprint_image") {
                    s.blueprint_image = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("program_background") {
                    s.program_background = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("color") && doc.is_container(f.idx) {
                    let vals: Vec<u8> = doc
                        .members_ro(f.idx)
                        .filter_map(|e| doc.val_int(e.idx).map(|n| n.clamp(0, 255) as u8))
                        .collect();
                    if vals.len() >= 3 {
                        s.color = Some((vals[0], vals[1], vals[2]));
                    }
                }
            }
            db.specializations.insert(name.to_owned(), s);
        }
    }

    for file in txt_files(&game_dir.join("common/scientist_traits"))? {
        let doc = text_doc(&file)?;
        for m in doc.members_ro(0) {
            let Some(name) = m.key else { continue };
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut t = ScientistTrait { name: name.to_owned(), ..Default::default() };
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("icon") {
                    t.icon = ro_text(&doc, f.idx);
                } else if k.eq_ignore_ascii_case("modifier") && doc.is_container(f.idx) {
                    for md in doc.members_ro(f.idx) {
                        if let (Some(stat), Some(v)) = (md.key, doc.val_num(md.idx)) {
                            t.modifier.insert(stat.to_owned(), v as f32);
                        }
                    }
                }
            }
            db.scientist_traits.insert(name.to_owned(), t);
        }
    }

    for file in txt_files(&game_dir.join("common/special_projects/prototype_rewards"))? {
        let doc = text_doc(&file)?;
        for m in doc.members_ro(0) {
            let Some(name) = m.key else { continue };
            if !doc.is_container(m.idx) {
                continue;
            }
            let mut r = PrototypeReward { name: name.to_owned(), ..Default::default() };
            for f in doc.members_ro(m.idx) {
                let Some(k) = f.key else { continue };
                if k.eq_ignore_ascii_case("fire_only_once") {
                    r.fire_only_once = doc.val_bool(f.idx).unwrap_or(false);
                } else if k.eq_ignore_ascii_case("threshold") && doc.is_container(f.idx) {
                    for t in doc.members_ro(f.idx) {
                        match t.key {
                            Some("min") => r.threshold_min = doc.val_int(t.idx).unwrap_or(0),
                            Some("max") => r.threshold_max = doc.val_int(t.idx).unwrap_or(0),
                            _ => {}
                        }
                    }
                } else if k.eq_ignore_ascii_case("weight") && doc.is_container(f.idx) {
                    for w in doc.members_ro(f.idx) {
                        if w.key.map(|x| x.eq_ignore_ascii_case("base")).unwrap_or(false) {
                            r.weight_base = doc.val_num(w.idx).unwrap_or(0.0) as f32;
                        }
                    }
                } else if k.eq_ignore_ascii_case("option") && doc.is_container(f.idx) {
                    for o in doc.members_ro(f.idx) {
                        if o.key.map(|x| x.eq_ignore_ascii_case("token")).unwrap_or(false) {
                            if let Some(tok) = ro_text(&doc, o.idx) {
                                r.option_tokens.push(tok);
                            }
                        }
                    }
                }
            }
            db.rewards.insert(name.to_owned(), r);
        }
    }

    for file in txt_files(&game_dir.join("common/buildings"))? {
        let doc = text_doc(&file)?;
        for wrapper in doc.members_ro(0) {
            if !wrapper.key.map(|k| k.eq_ignore_ascii_case("buildings")).unwrap_or(false)
                || !doc.is_container(wrapper.idx)
            {
                continue;
            }
            for m in doc.members_ro(wrapper.idx) {
                let Some(name) = m.key else { continue };
                if !doc.is_container(m.idx) {
                    continue;
                }
                let mut tags = Vec::new();
                let mut specs = Vec::new();
                let mut fac = ProjectFacility { name: name.to_owned(), ..Default::default() };
                for f in doc.members_ro(m.idx) {
                    let Some(k) = f.key else { continue };
                    if k.eq_ignore_ascii_case("base_cost") {
                        fac.base_cost = doc.val_int(f.idx).unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("per_level_extra_cost") {
                        fac.per_level_extra_cost = doc.val_int(f.idx).unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("per_controlled_building_extra_cost") {
                        fac.per_controlled_building_extra_cost = doc.val_int(f.idx).unwrap_or(0);
                    } else if k.eq_ignore_ascii_case("specialization") && doc.is_container(f.idx) {
                        specs = name_list(&doc, f.idx);
                    } else if k.eq_ignore_ascii_case("tags") && doc.is_container(f.idx) {
                        tags = name_list(&doc, f.idx);
                    } else if k.eq_ignore_ascii_case("level_cap") && doc.is_container(f.idx) {
                        for lc in doc.members_ro(f.idx) {
                            match lc.key {
                                Some("province_max") => {
                                    fac.level_cap_province = doc.val_int(lc.idx)
                                }
                                Some("state_max") => fac.level_cap_state = doc.val_int(lc.idx),
                                _ => {}
                            }
                        }
                    }
                }
                if tags.iter().any(|t| t == "facility") {
                    fac.specializations = specs;
                    db.facilities.insert(name.to_owned(), fac);
                }
            }
        }
    }

    Ok(db)
}

fn name_list(doc: &Doc, idx: u32) -> Vec<String> {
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

/// Runtime state of one special project in a facility.
#[derive(Clone, Debug)]
pub struct ProjectState {
    pub project: String,
    /// 0.0 … 1.0 completion.
    pub progress: f32,
    /// Breakthrough points per specialisation.
    pub breakthroughs: BTreeMap<String, f32>,
    pub iterations: u32,
    pub completed: bool,
    /// Facility building name, when assigned.
    pub facility: Option<String>,
    /// Assigned scientist trait ids.
    pub scientists: Vec<String>,
}

impl ProjectState {
    pub fn new(project: impl Into<String>) -> Self {
        Self {
            project: project.into(),
            progress: 0.0,
            breakthroughs: BTreeMap::new(),
            iterations: 0,
            completed: false,
            facility: None,
            scientists: Vec::new(),
        }
    }

    /// Breakthrough requirement for a specialisation, from the project.
    pub fn required_breakthrough(&self, db: &SpecialProjectDb, spec: &str) -> f32 {
        db.projects
            .get(&self.project)
            .and_then(|p| p.breakthrough_cost.get(spec).copied())
            .unwrap_or(0) as f32
    }

    /// Add breakthrough points (e.g. from a breakthrough reward).
    pub fn add_breakthrough(&mut self, spec: &str, amount: f32) {
        *self.breakthroughs.entry(spec.to_owned()).or_insert(0.0) += amount.max(0.0);
    }

    /// Whether every specialisation's breakthrough cost is covered.
    pub fn has_breakthroughs(&self, db: &SpecialProjectDb) -> bool {
        let Some(p) = db.projects.get(&self.project) else { return false };
        p.breakthrough_cost
            .iter()
            .all(|(spec, cost)| self.breakthroughs.get(spec).copied().unwrap_or(0.0) >= *cost as f32)
    }

    /// Progress granted by one prototype iteration: `1 / midpoint` of the
    /// project's complexity range (`sp_complexity` min/max are iteration
    /// bounds).
    pub fn iteration_progress(&self, db: &SpecialProjectDb) -> f32 {
        let Some(p) = db.projects.get(&self.project) else { return 0.0 };
        let Some((min, max)) = p.complexity_range(&db.constants) else { return 0.0 };
        let mid = ((min + max) / 2.0).max(1.0);
        1.0 / mid
    }

    /// Hours per iteration after scientist speed modifiers.
    pub fn iteration_hours(&self, db: &SpecialProjectDb) -> Option<f32> {
        let p = db.projects.get(&self.project)?;
        let days = p.prototype_time_days(&db.constants)?;
        let speed = self.scientist_speed(db);
        Some(days * 24.0 / (1.0 + speed))
    }

    /// Sum of `special_project_speed_factor` from assigned scientist traits.
    pub fn scientist_speed(&self, db: &SpecialProjectDb) -> f32 {
        self.scientists
            .iter()
            .filter_map(|id| db.scientist_traits.get(id))
            .filter_map(|t| t.modifier.get("special_project_speed_factor"))
            .sum()
    }

    /// Run one prototype iteration, clamping at completion.
    pub fn run_iteration(&mut self, db: &SpecialProjectDb) -> f32 {
        if self.completed {
            return 0.0;
        }
        let gain = self.iteration_progress(db);
        self.progress = (self.progress + gain).min(1.0);
        self.iterations += 1;
        if self.progress >= 1.0 {
            self.completed = true;
        }
        gain
    }

    /// Apply a scripted progress reward (`sp_progress.gain.<level>`,
    /// e.g. `medium` = 0.1).
    pub fn apply_progress_reward(&mut self, db: &SpecialProjectDb, level: &str) -> f32 {
        let gain = resolve_constant(&db.constants, &format!("sp_progress.gain.{level}"))
            .unwrap_or(0.0);
        self.progress = (self.progress + gain).min(1.0);
        if self.progress >= 1.0 {
            self.completed = true;
        }
        gain
    }

    /// Reward pools available at the current progress percentage,
    /// filtered by threshold and `fire_only_once` (the caller tracks what
    /// already fired).
    pub fn eligible_rewards<'a>(
        &self,
        db: &'a SpecialProjectDb,
        pool: &[String],
        already_fired: &[String],
    ) -> Vec<&'a PrototypeReward> {
        let pct = self.progress * 100.0;
        pool.iter()
            .filter_map(|n| db.rewards.get(n))
            .filter(|r| pct >= r.threshold_min as f32 && pct <= r.threshold_max as f32)
            .filter(|r| !(r.fire_only_once && already_fired.contains(&r.name)))
            .collect()
    }

    /// Deterministic weighted pick from `rewards` using `roll` in `[0, 1)`.
    pub fn pick_reward<'a>(rewards: &[&'a PrototypeReward], roll: f32) -> Option<&'a PrototypeReward> {
        let total: f32 = rewards.iter().map(|r| r.weight_base.max(0.0)).sum();
        if total <= 0.0 {
            return rewards.first().copied();
        }
        let target = roll.clamp(0.0, 0.999_999) * total;
        let mut acc = 0.0;
        for r in rewards {
            acc += r.weight_base.max(0.0);
            if target < acc {
                return Some(*r);
            }
        }
        rewards.last().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constants() -> SpConstants {
        let mut c = BTreeMap::new();
        let mut complexity = BTreeMap::new();
        complexity.insert(
            "medium".to_owned(),
            SpValue::Group(BTreeMap::from([
                ("min".to_owned(), SpValue::Num(15.0)),
                ("max".to_owned(), SpValue::Num(20.0)),
            ])),
        );
        c.insert("sp_complexity".to_owned(), SpValue::Group(complexity));
        let mut time = BTreeMap::new();
        time.insert(
            "prototype".to_owned(),
            SpValue::Group(BTreeMap::from([("medium".to_owned(), SpValue::Num(60.0))])),
        );
        c.insert("sp_time".to_owned(), SpValue::Group(time));
        c.insert(
            "sp_progress".to_owned(),
            SpValue::Group(BTreeMap::from([(
                "gain".to_owned(),
                SpValue::Group(BTreeMap::from([("medium".to_owned(), SpValue::Num(0.1))])),
            )])),
        );
        c
    }

    fn synthetic_db() -> SpecialProjectDb {
        let mut db = SpecialProjectDb { constants: constants(), ..Default::default() };
        db.projects.insert(
            "sp_test".to_owned(),
            SpecialProject {
                name: "sp_test".to_owned(),
                specialization: Some("specialization_air".to_owned()),
                project_tags: vec!["sp_tag_aircraft".to_owned()],
                parents: vec!["sp_parent".to_owned()],
                breakthrough_cost: BTreeMap::from([("specialization_air".to_owned(), 1)]),
                resource_cost: BTreeMap::from([("steel".to_owned(), 4)]),
                prototype_time: Some("sp_time.prototype.medium".to_owned()),
                complexity: Some("sp_complexity.medium".to_owned()),
                generic_rewards: vec!["reward_a".to_owned(), "reward_b".to_owned()],
                ..Default::default()
            },
        );
        db.scientist_traits.insert(
            "scientist_trait_genius".to_owned(),
            ScientistTrait {
                name: "scientist_trait_genius".to_owned(),
                modifier: BTreeMap::from([("special_project_speed_factor".to_owned(), 0.1)]),
                ..Default::default()
            },
        );
        db.rewards.insert(
            "reward_a".to_owned(),
            PrototypeReward {
                name: "reward_a".to_owned(),
                threshold_min: 0,
                threshold_max: 100,
                weight_base: 1.0,
                fire_only_once: true,
                ..Default::default()
            },
        );
        db.rewards.insert(
            "reward_b".to_owned(),
            PrototypeReward {
                name: "reward_b".to_owned(),
                threshold_min: 50,
                threshold_max: 100,
                weight_base: 3.0,
                ..Default::default()
            },
        );
        db
    }

    #[test]
    fn synthetic_constant_resolution() {
        let db = synthetic_db();
        assert_eq!(resolve_constant(&db.constants, "sp_time.prototype.medium"), Some(60.0));
        assert_eq!(resolve_constant(&db.constants, "sp_complexity.medium.max"), Some(20.0));
        assert_eq!(resolve_constant(&db.constants, "missing.path"), None);
    }

    #[test]
    fn synthetic_project_ranges_and_prototype_time() {
        let db = synthetic_db();
        let p = &db.projects["sp_test"];
        assert_eq!(p.complexity_range(&db.constants), Some((15.0, 20.0)));
        assert_eq!(p.prototype_time_days(&db.constants), Some(60.0));
    }

    #[test]
    fn synthetic_iterations_and_completion() {
        let db = synthetic_db();
        let mut s = ProjectState::new("sp_test");
        // midpoint 17.5 -> 1/17.5 per iteration
        assert!((s.iteration_progress(&db) - 1.0 / 17.5).abs() < 1e-6);
        for _ in 0..18 {
            s.run_iteration(&db);
        }
        assert!(s.completed);
        assert_eq!(s.progress, 1.0);
        assert_eq!(s.iterations, 18);
        assert_eq!(s.run_iteration(&db), 0.0);
    }

    #[test]
    fn synthetic_breakthrough_gate() {
        let db = synthetic_db();
        let mut s = ProjectState::new("sp_test");
        assert!(!s.has_breakthroughs(&db));
        s.add_breakthrough("specialization_air", 0.5);
        assert!(!s.has_breakthroughs(&db));
        s.add_breakthrough("specialization_air", 0.5);
        assert!(s.has_breakthroughs(&db));
    }

    #[test]
    fn synthetic_scientist_speed_and_reward_selection() {
        let db = synthetic_db();
        let mut s = ProjectState::new("sp_test");
        assert_eq!(s.scientist_speed(&db), 0.0);
        s.scientists.push("scientist_trait_genius".to_owned());
        assert!((s.scientist_speed(&db) - 0.1).abs() < 1e-6);
        // 60 days * 24 / 1.1
        assert!((s.iteration_hours(&db).unwrap() - 60.0 * 24.0 / 1.1).abs() < 1e-3);

        s.progress = 0.25;
        let pool = db.projects["sp_test"].generic_rewards.clone();
        let eligible = s.eligible_rewards(&db, &pool, &[]);
        assert_eq!(eligible.len(), 1);
        assert_eq!(eligible[0].name, "reward_a");
        s.progress = 0.75;
        let eligible = s.eligible_rewards(&db, &pool, &[]);
        assert_eq!(eligible.len(), 2);
        // weights 1 and 3: roll 0.0 -> a, roll 0.9 -> b
        assert_eq!(ProjectState::pick_reward(&eligible, 0.0).unwrap().name, "reward_a");
        assert_eq!(ProjectState::pick_reward(&eligible, 0.9).unwrap().name, "reward_b");
        let fired = vec!["reward_a".to_owned()];
        let eligible = s.eligible_rewards(&db, &pool, &fired);
        assert_eq!(eligible.len(), 1);
        assert_eq!(eligible[0].name, "reward_b");
    }

    #[test]
    fn synthetic_progress_reward() {
        let db = synthetic_db();
        let mut s = ProjectState::new("sp_test");
        assert!((s.apply_progress_reward(&db, "medium") - 0.1).abs() < 1e-6);
        assert!(!s.completed);
        for _ in 0..10 {
            s.apply_progress_reward(&db, "medium");
        }
        assert!(s.completed);
    }

    fn game_dir() -> Option<std::path::PathBuf> {
        std::env::var_os("HOI4_DIR").filter(|v| !v.is_empty()).map(std::path::PathBuf::from)
    }

    #[test]
    fn real_special_project_db_loads() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run real special project test");
            return;
        };
        let db = load_special_project_db(&dir).unwrap();
        assert!(db.projects.len() >= 49, "projects: {}", db.projects.len());
        assert!(db.rewards.len() > 30, "rewards: {}", db.rewards.len());
        assert!(db.scientist_traits.len() > 5);
        assert!(db.specializations.contains_key("specialization_air"));
        assert!(db.facilities.contains_key("air_facility"));
        assert!(db.facilities.contains_key("nuclear_facility"));
        assert_eq!(resolve_constant(&db.constants, "sp_time.prototype.medium"), Some(60.0));
        assert_eq!(resolve_constant(&db.constants, "sp_complexity.medium.min"), Some(15.0));
        assert_eq!(resolve_constant(&db.constants, "sp_complexity.medium.max"), Some(20.0));
        let p = db.projects.get("sp_air_bouncing_bomb").expect("sp_air_bouncing_bomb");
        assert_eq!(p.specialization.as_deref(), Some("specialization_air"));
        assert!(p.project_tags.contains(&"sp_tag_bomb".to_owned()));
        assert!(p.complexity_range(&db.constants).is_some());
        assert!(p.prototype_time_days(&db.constants).is_some());
        assert!(!p.generic_rewards.is_empty());
        assert!(p.breakthrough_cost.contains_key("specialization_air"));
    }
}
