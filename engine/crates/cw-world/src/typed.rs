//! S5 typed readers — semantic views over the generic cw-db layer
//! for the databases the rest of the engine stack consumes
//! (session-34 queue item; the S6 composed families read these).
//!
//! * **Ideas** (`common/ideas/*.txt`): the two-level
//!   `ideas = { <slot> = { <idea> = {…} } }` catalog — slots feed the
//!   S6 `<slot>_cost_factor` composed family (session-33).
//! * **Idea tags** (`common/idea_tags/*.txt`): slot definitions with
//!   `idea_cost_factor` modifiers — the S6 `idea_tags` lookup.
//! * **Technologies** (`common/technologies/*.txt`): research tree —
//!   costs, years, folders/positions, categories (S6
//!   `<techcat>_cost_factor`), path links, raw modifier members
//!   (S6 semantics live in the modifier registry).
//! * **Buildings** (`common/buildings/*.txt`): construction defs —
//!   costs, level caps, provincial vs state (S6
//!   `production_speed_<building>_factor`).
//!
//! Raw blocks (allowed/cancel/ai_will_do/…) are kept as container
//! indices — they are S7 script, evaluated by the evaluator layer,
//! never re-parsed here (the honesty rule from exec.rs).

use cw_parser::Val;
use std::collections::BTreeMap;
use std::path::Path;

fn f64_of(v: &Val) -> Option<f64> {
    match v {
        Val::Bare(s) | Val::Str(s) => s.parse().ok(),
        Val::F32(f) | Val::F64(f) => Some(*f),
        Val::I32(i) => Some(*i as f64),
        Val::U32(u) => Some(*u as f64),
        Val::I64(i) => Some(*i as f64),
        _ => None,
    }
}

fn i64_of(v: &Val) -> Option<i64> {
    match v {
        Val::Bare(s) | Val::Str(s) => s.parse().ok(),
        Val::I32(i) => Some(*i as i64),
        Val::U32(u) => Some(*u as i64),
        Val::I64(i) => Some(*i),
        _ => None,
    }
}

fn text_of(v: &Val) -> Option<String> {
    match v {
        Val::Bare(s) | Val::Str(s) => Some(s.clone()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Ideas
// ---------------------------------------------------------------------------

/// One idea (a leaf of the `ideas = { slot = { idea = {…} } }` tree).
#[derive(Clone, Debug, Default)]
pub struct Idea {
    /// The slot (aircraft_manufacturer, tank_manufacturer, …).
    pub slot: String,
    pub name: String,
    pub picture: Option<String>,
    /// `designer = yes` / `research_team`-style flags (raw keys kept).
    pub flags: Vec<String>,
    /// `cost` (political power).
    pub cost: Option<i64>,
    /// `research_bonus` — technology category -> bonus.
    pub research_bonus: BTreeMap<String, f64>,
    /// `traits` — idea-trait tokens.
    pub traits: Vec<String>,
    /// Raw `allowed` / `available` / `cancel` / `ai_will_do` /
    /// `equipment_bonus` / `on_add` block indices (S7 script).
    pub raw_blocks: BTreeMap<String, u32>,
    /// Members not otherwise modeled (modifier blocks — S6 raw).
    pub other_members: BTreeMap<String, u32>,
}

/// The full ideas catalog: slot -> ordered idea list.
pub type IdeaDb = BTreeMap<String, Vec<Idea>>;

/// Load every `common/ideas/*.txt` (nested two-level wrapper shape:
/// `ideas = { <slot> = { <idea> = {…} } }`).
pub fn load_ideas(dir: &Path) -> Result<IdeaDb, String> {
    let mut db: IdeaDb = BTreeMap::new();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files.sort();
    for path in files {
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = cw_parser::text::parse(&data, 0)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        for outer in doc.members(0) {
            if outer.key.as_deref() != Some("ideas") {
                continue;
            }
            let Val::Container(_) = outer.val else { continue };
            for slot in doc.members(outer.idx) {
                let Some(slot_name) = slot.key.clone() else { continue };
                let Val::Container(_) = slot.val else { continue };
                for idea_m in doc.members(slot.idx) {
                    let Some(idea_name) = idea_m.key.clone() else { continue };
                    let Val::Container(_) = idea_m.val else { continue };
                    let mut idea = Idea {
                        slot: slot_name.clone(),
                        name: idea_name.clone(),
                        ..Default::default()
                    };
                    for f in doc.members(idea_m.idx) {
                        let Some(k) = f.key.clone() else { continue };
                        match k.as_str() {
                            "picture" => idea.picture = text_of(&f.val),
                            "cost" => idea.cost = i64_of(&f.val),
                            "traits" => {
                                if let Val::Container(_) = f.val {
                                    for t in doc.elements(f.idx) {
                                        if let Some(s) = text_of(&t.val) {
                                            idea.traits.push(s);
                                        }
                                    }
                                }
                            }
                            "research_bonus" => {
                                if let Val::Container(_) = f.val {
                                    for rb in doc.members(f.idx) {
                                        if let (Some(cat), Some(v)) =
                                            (&rb.key, f64_of(&rb.val))
                                        {
                                            idea.research_bonus.insert(cat.clone(), v);
                                        }
                                    }
                                }
                            }
                            "allowed" | "available" | "cancel" | "ai_will_do"
                            | "equipment_bonus" | "on_add" | "allowed_to_remove" => {
                                if let Val::Container(_) = f.val {
                                    idea.raw_blocks.insert(k.clone(), f.idx);
                                }
                            }
                            _ => match &f.val {
                                Val::Bool(true) => idea.flags.push(k.clone()),
                                Val::Container(_) => {
                                    idea.other_members.insert(k.clone(), f.idx);
                                }
                                _ => {}
                            },
                        }
                    }
                    db.entry(slot_name.clone()).or_default().push(idea);
                }
            }
        }
    }
    Ok(db)
}

// ---------------------------------------------------------------------------
// Idea tags (slot definitions; S6 idea_cost_factor family)
// ---------------------------------------------------------------------------

/// One `idea_categories = { <category> = { … } }` entry — slot
/// definitions grouped by category (the S6 idea_cost_factor source).
#[derive(Clone, Debug, Default)]
pub struct IdeaTag {
    /// The category name (hidden_ideas, government, …).
    pub name: String,
    /// `slot = X` members (country slots).
    pub slots: Vec<String>,
    /// `character_slot = X` members.
    pub character_slots: Vec<String>,
    pub ledger: Option<String>,
    pub cost: Option<i64>,
    pub removal_cost: Option<i64>,
    /// Raw container members (S7 script).
    pub raw: BTreeMap<String, u32>,
}

/// Category name -> definition.
pub type IdeaTagDb = BTreeMap<String, IdeaTag>;

/// Every slot referenced by any category (country + character
/// slots), for membership cross-checks.
pub fn idea_tag_slots(db: &IdeaTagDb) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for t in db.values() {
        out.extend(t.slots.iter().cloned());
        out.extend(t.character_slots.iter().cloned());
    }
    out
}

pub fn load_idea_tags(dir: &Path) -> Result<IdeaTagDb, String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files.sort();
    let mut out = IdeaTagDb::new();
    for path in files {
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = cw_parser::text::parse(&data, 0)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        for outer in doc.members(0) {
            if outer.key.as_deref() != Some("idea_categories") {
                continue;
            }
            let Val::Container(_) = outer.val else { continue };
            for tag in doc.members(outer.idx) {
                let Some(name) = tag.key.clone() else { continue };
                let Val::Container(_) = tag.val else { continue };
                let mut it = IdeaTag { name: name.clone(), ..Default::default() };
                for f in doc.members(tag.idx) {
                    let Some(k) = f.key.clone() else { continue };
                    match k.as_str() {
                        "slot" => {
                            if let Some(s) = text_of(&f.val) {
                                it.slots.push(s);
                            }
                        }
                        "character_slot" => {
                            if let Some(s) = text_of(&f.val) {
                                it.character_slots.push(s);
                            }
                        }
                        "ledger" => it.ledger = text_of(&f.val),
                        "cost" => it.cost = i64_of(&f.val),
                        "removal_cost" => it.removal_cost = i64_of(&f.val),
                        _ => {
                            if let Val::Container(_) = f.val {
                                it.raw.insert(k.clone(), f.idx);
                            }
                        }
                    }
                }
                out.insert(name, it);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Technologies
// ---------------------------------------------------------------------------

/// One `path = { leads_to_tech = X research_cost_coeff = N }`.
#[derive(Clone, Debug, Default)]
pub struct TechPath {
    pub leads_to: String,
    pub cost_coeff: f64,
}

/// One technology.
#[derive(Clone, Debug, Default)]
pub struct Technology {
    pub id: String,
    /// `research_cost` (base coefficient).
    pub research_cost: Option<f64>,
    pub start_year: Option<i64>,
    /// `folder = { name = X position = { x y } }`.
    pub folder: Option<(String, i64, i64)>,
    /// `categories = { … }`.
    pub categories: Vec<String>,
    /// `path = {…}` entries.
    pub paths: Vec<TechPath>,
    /// Raw blocks (allowed/available/ai_will_do/…): S7 script.
    pub raw_blocks: BTreeMap<String, u32>,
    /// Plain scalar/flag members not otherwise modeled — the
    /// MODIFIER members (production_*_factor etc., S6 semantics).
    pub modifiers: BTreeMap<String, f64>,
    /// Remaining raw container members (equipment_bonus, …).
    pub raw_containers: BTreeMap<String, u32>,
    /// The tech's parsed document (docs arena index — the research
    /// runtime holds the docs to score ai_will_do).
    pub doc_id: usize,
    /// The tech block's member index inside `doc_id`.
    pub block_idx: u32,
}

pub type TechDb = BTreeMap<String, Technology>;

/// Load the technology database WITHOUT the parsed docs.
pub fn load_technologies(dir: &Path) -> Result<TechDb, String> {
    Ok(load_technologies_with_docs(dir)?.0)
}

/// Load the tech db + the parsed technology documents (the research
/// runtime scores ai_will_do blocks — it needs the docs).
pub fn load_technologies_with_docs(
    dir: &Path,
) -> Result<(TechDb, Vec<cw_parser::Doc>), String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files.sort();
    let mut out = TechDb::new();
    let mut docs = Vec::new();
    for path in files {
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = cw_parser::text::parse(&data, 0)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let doc_id = docs.len();
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        for outer in doc.members(0) {
            if outer.key.as_deref() != Some("technologies") {
                continue;
            }
            let Val::Container(_) = outer.val else { continue };
            for tm in doc.members(outer.idx) {
                let Some(id) = tm.key.clone() else { continue };
                let Val::Container(_) = tm.val else { continue };
                let mut t = Technology {
                    id: id.clone(),
                    doc_id,
                    block_idx: tm.idx,
                    ..Default::default()
                };
                for f in doc.members(tm.idx) {
                    let Some(k) = f.key.clone() else { continue };
                    match k.as_str() {
                        "research_cost" => t.research_cost = f64_of(&f.val),
                        "start_year" => t.start_year = i64_of(&f.val),
                        "categories" => {
                            if let Val::Container(_) = f.val {
                                for c in doc.elements(f.idx) {
                                    if let Some(s) = text_of(&c.val) {
                                        t.categories.push(s);
                                    }
                                }
                            }
                        }
                        "path" => {
                            if let Val::Container(_) = f.val {
                                let mut p = TechPath::default();
                                for pf in doc.members(f.idx) {
                                    match pf.key.as_deref() {
                                        Some("leads_to_tech") => {
                                            p.leads_to = text_of(&pf.val).unwrap_or_default()
                                        }
                                        Some("research_cost_coeff") => {
                                            p.cost_coeff = f64_of(&pf.val).unwrap_or(0.0)
                                        }
                                        _ => {}
                                    }
                                }
                                if !p.leads_to.is_empty() {
                                    t.paths.push(p);
                                }
                            }
                        }
                        "folder" => {
                            if let Val::Container(_) = f.val {
                                let mut name = None;
                                let mut pos = (0i64, 0i64);
                                for ff in doc.members(f.idx) {
                                    match ff.key.as_deref() {
                                        Some("name") => name = text_of(&ff.val),
                                        Some("position") => {
                                            if let Val::Container(_) = ff.val {
                                                let els: Vec<i64> = doc
                                                    .elements(ff.idx)
                                                    .filter_map(|e| i64_of(&e.val))
                                                    .collect();
                                                if els.len() == 2 {
                                                    pos = (els[0], els[1]);
                                                }
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                if let Some(n) = name {
                                    t.folder = Some((n, pos.0, pos.1));
                                }
                            }
                        }
                        "allowed" | "available" | "ai_will_do" | "on_research_complete"
                        | "research_cost_coeff" | "leading_to" => {
                            if let Val::Container(_) = f.val {
                                t.raw_blocks.insert(k.clone(), f.idx);
                            }
                        }
                        _ => match &f.val {
                            Val::Container(_) => {
                                t.raw_containers.insert(k.clone(), f.idx);
                            }
                            v => {
                                if let Some(n) = f64_of(v) {
                                    t.modifiers.insert(k.clone(), n);
                                }
                            }
                        },
                    }
                }
                out.insert(id, t);
            }
        }
        docs.push(doc);
    }
    Ok((out, docs))
}

// ---------------------------------------------------------------------------
// Buildings
// ---------------------------------------------------------------------------

/// One building definition.
#[derive(Clone, Debug, Default)]
pub struct Building {
    pub id: String,
    /// `base_cost` (civilian factories).
    pub base_cost: Option<f64>,
    /// `value` (per level).
    pub value: Option<i64>,
    /// `province_max` — present = a PROVINCIAL building.
    pub provincial: bool,
    pub province_max: Option<i64>,
    /// `level_cap = { state_max = N }` (state buildings).
    pub state_max: Option<i64>,
    /// `max_level` / `level`-style raw caps kept as parsed.
    pub icon_frame: Option<i64>,
    /// Plain modifier members (local_building_slots_factor, …, S6).
    pub modifiers: BTreeMap<String, f64>,
    /// Raw container members (level_cap, country_modifiers,
    /// state_modifiers, on_build, … — S7/S6 script).
    pub raw_containers: BTreeMap<String, u32>,
    pub flags: Vec<String>,
}

pub type BuildingDb = BTreeMap<String, Building>;

pub fn load_buildings(dir: &Path) -> Result<BuildingDb, String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files.sort();
    let mut out = BuildingDb::new();    for path in files {
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = cw_parser::text::parse(&data, 0)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        for outer in doc.members(0) {
            if outer.key.as_deref() != Some("buildings") {
                continue;
            }
            let Val::Container(_) = outer.val else { continue };
            for bm in doc.members(outer.idx) {
                let Some(id) = bm.key.clone() else { continue };
                let Val::Container(_) = bm.val else { continue };
                let mut b = Building { id: id.clone(), ..Default::default() };
                for f in doc.members(bm.idx) {
                    let Some(k) = f.key.clone() else { continue };
                    match k.as_str() {
                        "base_cost" => b.base_cost = f64_of(&f.val),
                        "value" => b.value = i64_of(&f.val),
                        "province_max" => {
                            b.provincial = true;
                            b.province_max = i64_of(&f.val);
                        }
                        "icon_frame" => b.icon_frame = i64_of(&f.val),
                        "level_cap" => {
                            if let Val::Container(_) = f.val {
                                b.raw_containers.insert(k.clone(), f.idx);
                                for lc in doc.members(f.idx) {
                                    match lc.key.as_deref() {
                                        Some("state_max") => b.state_max = i64_of(&lc.val),
                                        Some("province_max") => {
                                            b.provincial = true;
                                            b.province_max = i64_of(&lc.val);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        _ => match &f.val {
                            Val::Bool(true) => b.flags.push(k.clone()),
                            Val::Container(_) => {
                                b.raw_containers.insert(k.clone(), f.idx);
                            }
                            v => {
                                if let Some(n) = f64_of(v) {
                                    b.modifiers.insert(k.clone(), n);
                                }
                            }
                        },
                    }
                }
                out.insert(id, b);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Equipment (common/units/equipment/*.txt — the S5 equipment view)
// ---------------------------------------------------------------------------

/// One equipment definition.
#[derive(Clone, Debug, Default)]
pub struct EquipmentDef {
    pub name: String,
    pub is_archetype: bool,
    /// `type = {…}` subunit-type tags.
    pub types: Vec<String>,
    pub year: Option<i64>,
    /// `build_cost_ic = N` (concrete equipment only — the production
    /// line cost; archetype+0x358, sub_10133df40, session-47
    /// production evidence).
    pub build_cost_ic: Option<f64>,
    /// `archetype = <name>` — the owning archetype (concrete
    /// equipment; the subunit `need` surface references these).
    pub archetype: Option<String>,
}

/// Load every equipment definition (common/units/equipment).
pub fn load_equipment(dir: &Path) -> Result<BTreeMap<String, EquipmentDef>, String> {
    let mut files_list: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files_list.sort();
    let mut out = BTreeMap::new();
    for path in files_list {
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = cw_parser::text::parse(&data, 0)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        for outer in doc.members(0) {
            if outer.key.as_deref() != Some("equipments") {
                continue;
            }
            let Val::Container(_) = outer.val else { continue };
            for em in doc.members(outer.idx) {
                let Some(name) = em.key.clone() else { continue };
                let Val::Container(_) = em.val else { continue };
                let mut def = EquipmentDef { name: name.clone(), ..Default::default() };
                for f in doc.members(em.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "is_archetype" => {
                            def.is_archetype = matches!(&f.val, Val::Bool(true))
                                || matches!(&f.val, Val::Bare(s) | Val::Str(s)
                                    if s.eq_ignore_ascii_case("yes"));
                        }
                        Some(ref k) if k == "year" => {
                            def.year = text_of(&f.val).and_then(|s| s.parse().ok())
                        }
                        Some(ref k) if k == "build_cost_ic" => {
                            def.build_cost_ic = match &f.val {
                                Val::F32(x) | Val::F64(x) => Some(*x),
                                Val::I32(x) => Some(*x as f64),
                                Val::Bare(s) | Val::Str(s) => s.parse().ok(),
                                _ => None,
                            };
                        }
                        Some(ref k) if k == "archetype" => {
                            def.archetype = text_of(&f.val)
                        }
                        Some(ref k) if k == "type" => {
                            if let Val::Container(_) = f.val {
                                for t in doc.elements(f.idx) {
                                    if let Some(s) = text_of(&t.val) {
                                        def.types.push(s);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                out.insert(name, def);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Decisions (common/decisions + common/decisions/categories — the S5 view)
// ---------------------------------------------------------------------------

/// One decision (a leaf of `<category> = { <decision> = {…} }`).
#[derive(Clone, Debug, Default)]
pub struct Decision {
    pub id: String,
    /// The owning category (the file's top-level key).
    pub category: String,
    pub icon: Option<String>,
    pub priority: Option<i64>,
    pub cost: Option<f64>,
    pub fire_only_once: bool,
    /// Raw trigger/effect blocks (allowed/visible/available/
    /// complete_effect/…): container indices — S7 evaluation.
    pub raw_blocks: BTreeMap<String, u32>,
}

/// The decision catalog: category -> decisions in file order.
pub type DecisionDb = BTreeMap<String, Vec<Decision>>;

/// `decisions_categories`/categories/*.txt entries.
#[derive(Clone, Debug, Default)]
pub struct DecisionCategory {
    pub id: String,
    pub icon: Option<String>,
    pub cost: Option<f64>,
}

pub fn load_decisions(dir: &Path) -> Result<DecisionDb, String> {
    let mut files_list: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .filter(|p| !p.to_string_lossy().contains("categories"))
        .collect();
    files_list.sort();
    let mut out = DecisionDb::new();
    for path in files_list {
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = cw_parser::text::parse(&data, 0)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        for cat in doc.members(0) {
            let Some(cat_name) = cat.key.clone() else { continue };
            let Val::Container(_) = cat.val else { continue };
            for dm in doc.members(cat.idx) {
                let Some(id) = dm.key.clone() else { continue };
                let Val::Container(_) = dm.val else { continue };
                let mut d = Decision {
                    id: id.clone(),
                    category: cat_name.clone(),
                    ..Default::default()
                };
                for f in doc.members(dm.idx) {
                    let Some(k) = f.key.clone() else { continue };
                    match k.to_ascii_lowercase().as_str() {
                        "icon" => d.icon = text_of(&f.val),
                        "priority" => d.priority = text_of(&f.val).and_then(|s| s.parse().ok()),
                        "cost" => d.cost = f64_of(&f.val),
                        "fire_only_once" => {
                            d.fire_only_once = matches!(&f.val, Val::Bool(true))
                                || matches!(&f.val, Val::Bare(s) | Val::Str(s)
                                    if s.eq_ignore_ascii_case("yes"));
                        }
                        _ => {
                            if let Val::Container(_) = f.val {
                                d.raw_blocks.insert(k.to_ascii_lowercase(), f.idx);
                            }
                        }
                    }
                }
                out.entry(cat_name.clone()).or_default().push(d);
            }
        }
    }
    Ok(out)
}

pub fn load_decision_categories(dir: &Path) -> Result<BTreeMap<String, DecisionCategory>, String> {
    let mut files_list: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files_list.sort();
    let mut out = BTreeMap::new();
    for path in files_list {
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = cw_parser::text::parse(&data, 0)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let doc = cw_parser::Doc {
            path: path.to_string_lossy().into_owned(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        for outer in doc.members(0) {
            let Some(key) = outer.key.clone() else { continue };
            let Val::Container(_) = outer.val else { continue };
            // categories files use `decisions_categories = { … }`
            let items: Vec<(String, u32)> = if key.eq_ignore_ascii_case("decisions_categories") {
                doc.members(outer.idx)
                    .filter_map(|c| c.key.clone().map(|k| (k, c.idx)))
                    .collect()
            } else {
                vec![(key, outer.idx)]
            };
            for (name, idx) in items {
                let mut c = DecisionCategory { id: name.clone(), ..Default::default() };
                for f in doc.members(idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "icon" => c.icon = text_of(&f.val),
                        Some(ref k) if k == "cost" => c.cost = f64_of(&f.val),
                        _ => {}
                    }
                }
                out.insert(name, c);
            }
        }
    }
    Ok(out)
}
