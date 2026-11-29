//! Decision execution runtime (`common/decisions/*.txt` + categories).
//!
//! Evaluates `allowed` / `visible` / `available` trigger gates against the
//! live [`World`] (combining `triggers::TriggerCtx` + `ScriptedTriggers` and
//! `exec::eval_trigger_public`), executes `complete_effect` on take, tracks
//! `days_remove` timers, `days_re_enable` cooldowns, and `fire_only_once`
//! flags, and fires `remove_effect` on daily timer expiry.

use crate::exec::{exec_effects, eval_trigger_public, CountryState, ExecConfig};
use crate::triggers::{ScriptedTriggers, TriggerCtx, TriggerVerdict};
use crate::typed::{load_ideas, IdeaDb};
use crate::{ro_flag_yes, ro_text, sorted_txt, text_doc, World};
use cw_parser::model::Doc;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Per-country runtime state for active/completed/cooling-down decisions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecisionRuntimeState {
    /// Active timed decisions: `decision_id -> days remaining` until `remove_effect`.
    pub active_timers: HashMap<String, u32>,
    /// Decisions with `fire_only_once = yes` that have already been taken.
    pub taken_once: HashSet<String>,
    /// Decisions currently on re-enable cooldown: `decision_id -> days remaining`.
    pub cooldowns: HashMap<String, u32>,
}

/// UI-ready projection of one visible decision for a country.
#[derive(Clone, Debug, PartialEq)]
pub struct DecisionView {
    pub id: String,
    pub category: String,
    pub icon: String,
    pub pp_cost: f32,
    pub days_remove: u32,
    pub days_re_enable: u32,
    pub fire_only_once: bool,
    pub can_take: bool,
    pub active_days_left: Option<u32>,
    pub cooldown_days_left: Option<u32>,
    pub reason: Option<String>,
}

/// Numeric literal or scoped variable (`var` / `var?default`) for cost/day fields.
#[derive(Clone, Debug)]
pub enum NumExpr {
    Literal(f64),
    Var { name: String, default: f64 },
}

impl NumExpr {
    fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        if let Ok(v) = s.parse::<f64>() {
            return Some(NumExpr::Literal(v));
        }
        if let Some((var, def)) = s.split_once('?') {
            let default = def.trim().parse::<f64>().unwrap_or(0.0);
            return Some(NumExpr::Var {
                name: crate::exec::vkey(var.trim()),
                default,
            });
        }
        Some(NumExpr::Var {
            name: crate::exec::vkey(s),
            default: 0.0,
        })
    }

    fn eval(&self, st: Option<&CountryState>) -> f64 {
        match self {
            NumExpr::Literal(v) => *v,
            NumExpr::Var { name, default } => st
                .and_then(|s| s.variables.get(name).copied())
                .unwrap_or(*default),
        }
    }
}

/// Parsed category metadata (`common/decisions/categories/*.txt`).
#[derive(Clone, Debug, Default)]
pub struct DecisionCategoryDef {
    pub id: String,
    pub icon: String,
    pub cost: Option<NumExpr>,
    pub priority: i64,
    pub doc_id: usize,
    pub allowed_idx: Option<u32>,
    pub visible_idx: Option<u32>,
}

/// Parsed decision entry (`common/decisions/*.txt`) with retained `Doc` indices
/// for live trigger evaluation and effect execution.
#[derive(Clone, Debug)]
pub struct DecisionDef {
    pub id: String,
    pub category: String,
    pub icon: String,
    pub priority: i64,
    pub cost: Option<NumExpr>,
    pub days_remove: Option<NumExpr>,
    pub days_re_enable: Option<NumExpr>,
    pub fire_only_once: bool,
    pub is_mission: bool,
    pub is_targeted: bool,
    pub doc_id: usize,
    pub allowed_idx: Option<u32>,
    pub visible_idx: Option<u32>,
    pub target_root_trigger_idx: Option<u32>,
    pub available_idx: Option<u32>,
    pub complete_effect_idx: Option<u32>,
    pub remove_effect_idx: Option<u32>,
}

/// Loaded decision catalog + backing parsed documents & trigger helpers.
pub struct DecisionCatalog {
    pub docs: Vec<Doc>,
    pub categories: BTreeMap<String, DecisionCategoryDef>,
    /// All decisions in deterministic file/category order.
    pub decisions: Vec<DecisionDef>,
    /// `decision_id` (lowercased) -> index in `decisions`.
    pub by_id: HashMap<String, usize>,
    pub scripted_triggers: Option<ScriptedTriggers>,
    pub idea_db: Option<IdeaDb>,
    pub idea_trait_index: BTreeMap<String, BTreeSet<String>>,
}

impl Default for DecisionCatalog {
    fn default() -> Self {
        Self {
            docs: Vec::new(),
            categories: BTreeMap::new(),
            decisions: Vec::new(),
            by_id: HashMap::new(),
            scripted_triggers: None,
            idea_db: None,
            idea_trait_index: BTreeMap::new(),
        }
    }
}

fn parse_doc_bytes(name: &str, bytes: Vec<u8>) -> Result<Doc, String> {
    let parsed = cw_parser::text::parse(&bytes, 0).map_err(|e| format!("{name}: {e}"))?;
    Ok(Doc {
        path: name.to_string(),
        data: bytes,
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: cw_parser::Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    })
}

fn parse_num_expr(doc: &Doc, idx: u32) -> Option<NumExpr> {
    if doc.is_container(idx) {
        return None;
    }
    if let Some(s) = doc.val_str(idx) {
        return NumExpr::parse(s);
    }
    match doc.decode(idx) {
        cw_parser::Val::F32(f) | cw_parser::Val::F64(f) => Some(NumExpr::Literal(f)),
        cw_parser::Val::I32(i) => Some(NumExpr::Literal(i as f64)),
        cw_parser::Val::U32(u) => Some(NumExpr::Literal(u as f64)),
        cw_parser::Val::I64(i) => Some(NumExpr::Literal(i as f64)),
        cw_parser::Val::U64(u) => Some(NumExpr::Literal(u as f64)),
        cw_parser::Val::Bare(s) | cw_parser::Val::Str(s) => NumExpr::parse(&s),
        _ => None,
    }
}

impl DecisionCatalog {
    fn ingest_categories_doc(&mut self, doc: Doc) {
        let doc_id = self.docs.len();
        for outer in doc.members_ro(0) {
            let Some(key) = outer.key else { continue };
            if !doc.is_container(outer.idx) {
                continue;
            }
            let items: Vec<(String, u32)> = if key.eq_ignore_ascii_case("decisions_categories") {
                doc.members_ro(outer.idx)
                    .filter_map(|c| {
                        let k = c.key?;
                        doc.is_container(c.idx).then(|| (k.to_string(), c.idx))
                    })
                    .collect()
            } else {
                vec![(key.to_string(), outer.idx)]
            };
            for (name, idx) in items {
                let mut cat = DecisionCategoryDef {
                    id: name.clone(),
                    doc_id,
                    ..Default::default()
                };
                for f in doc.members_ro(idx) {
                    let Some(k) = f.key else { continue };
                    match k.to_ascii_lowercase().as_str() {
                        "icon" => cat.icon = ro_text(&doc, f.idx).unwrap_or_default(),
                        "cost" => cat.cost = parse_num_expr(&doc, f.idx),
                        "priority" => cat.priority = doc.val_int(f.idx).unwrap_or(0),
                        "allowed" if doc.is_container(f.idx) => cat.allowed_idx = Some(f.idx),
                        "visible" if doc.is_container(f.idx) => cat.visible_idx = Some(f.idx),
                        _ => {}
                    }
                }
                self.categories.insert(name, cat);
            }
        }
        self.docs.push(doc);
    }

    fn ingest_decisions_doc(&mut self, doc: Doc) {
        let doc_id = self.docs.len();
        for cat in doc.members_ro(0) {
            let Some(cat_name) = cat.key else { continue };
            if !doc.is_container(cat.idx) {
                continue;
            }
            let cat_icon = self
                .categories
                .get(cat_name)
                .map(|c| c.icon.clone())
                .unwrap_or_default();
            for dm in doc.members_ro(cat.idx) {
                let Some(id) = dm.key else { continue };
                if !doc.is_container(dm.idx) {
                    continue;
                }
                let mut def = DecisionDef {
                    id: id.to_string(),
                    category: cat_name.to_string(),
                    icon: cat_icon.clone(),
                    priority: 0,
                    cost: None,
                    days_remove: None,
                    days_re_enable: None,
                    fire_only_once: false,
                    is_mission: false,
                    is_targeted: false,
                    doc_id,
                    allowed_idx: None,
                    visible_idx: None,
                    target_root_trigger_idx: None,
                    available_idx: None,
                    complete_effect_idx: None,
                    remove_effect_idx: None,
                };
                for f in doc.members_ro(dm.idx) {
                    let Some(k) = f.key else { continue };
                    match k.to_ascii_lowercase().as_str() {
                        "icon" => {
                            if let Some(s) = ro_text(&doc, f.idx) {
                                def.icon = s;
                            }
                        }
                        "priority" => def.priority = doc.val_int(f.idx).unwrap_or(0),
                        "cost" => def.cost = parse_num_expr(&doc, f.idx),
                        "days_remove" => def.days_remove = parse_num_expr(&doc, f.idx),
                        "days_re_enable" => def.days_re_enable = parse_num_expr(&doc, f.idx),
                        "fire_only_once" => {
                            def.fire_only_once = ro_flag_yes(&doc, f.idx).unwrap_or(false);
                        }
                        "activation" | "days_mission_timeout" => {
                            def.is_mission = true;
                        }
                        "state_target" => {
                            if ro_flag_yes(&doc, f.idx).unwrap_or(false) {
                                def.is_targeted = true;
                            }
                        }
                        "target_trigger" | "target_array" | "targets" => {
                            def.is_targeted = true;
                        }
                        "target_root_trigger" if doc.is_container(f.idx) => {
                            def.target_root_trigger_idx = Some(f.idx);
                        }
                        "allowed" if doc.is_container(f.idx) => def.allowed_idx = Some(f.idx),
                        "visible" if doc.is_container(f.idx) => def.visible_idx = Some(f.idx),
                        "available" if doc.is_container(f.idx) => def.available_idx = Some(f.idx),
                        "complete_effect" if doc.is_container(f.idx) => {
                            def.complete_effect_idx = Some(f.idx);
                        }
                        "remove_effect" if doc.is_container(f.idx) => {
                            def.remove_effect_idx = Some(f.idx);
                        }
                        _ => {}
                    }
                }
                let idx = self.decisions.len();
                self.by_id.insert(def.id.to_ascii_lowercase(), idx);
                self.decisions.push(def);
            }
        }
        self.docs.push(doc);
    }

    /// Build a catalog directly from inline script text (used by synthetic tests).
    pub fn from_script(decisions_txt: &str, categories_txt: Option<&str>) -> Result<Self, String> {
        let mut cat = Self::default();
        if let Some(ct) = categories_txt {
            let doc = parse_doc_bytes("<categories>", ct.as_bytes().to_vec())?;
            cat.ingest_categories_doc(doc);
        }
        let doc = parse_doc_bytes("<decisions>", decisions_txt.as_bytes().to_vec())?;
        cat.ingest_decisions_doc(doc);
        Ok(cat)
    }

    /// Load the full decision catalog + categories + scripted triggers + ideas
    /// from a HOI4 game directory.
    pub fn load(game_dir: &Path) -> Result<Self, String> {
        let mut cat = Self::default();
        let cat_dir = game_dir.join("common/decisions/categories");
        if cat_dir.is_dir() {
            for path in sorted_txt(&cat_dir) {
                let doc = text_doc(&path).map_err(|e| e.0)?;
                cat.ingest_categories_doc(doc);
            }
        }
        let dec_dir = game_dir.join("common/decisions");
        if dec_dir.is_dir() {
            for path in sorted_txt(&dec_dir) {
                if path.to_string_lossy().contains("categories") {
                    continue;
                }
                let doc = text_doc(&path).map_err(|e| e.0)?;
                cat.ingest_decisions_doc(doc);
            }
        }
        let st_dir = game_dir.join("common/scripted_triggers");
        if st_dir.is_dir() {
            cat.scripted_triggers = ScriptedTriggers::load(&st_dir).ok();
        }
        let ideas_dir = game_dir.join("common/ideas");
        if ideas_dir.is_dir() {
            if let Ok(ideas) = load_ideas(&ideas_dir) {
                let mut trait_idx: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
                for list in ideas.values() {
                    for idea in list {
                        for tr in &idea.traits {
                            trait_idx
                                .entry(tr.to_ascii_lowercase())
                                .or_default()
                                .insert(idea.name.clone());
                        }
                    }
                }
                cat.idea_trait_index = trait_idx;
                cat.idea_db = Some(ideas);
            }
        }
        Ok(cat)
    }

    /// Look up a decision definition by id (case-insensitive).
    pub fn get(&self, decision_id: &str) -> Option<&DecisionDef> {
        self.by_id
            .get(&decision_id.to_ascii_lowercase())
            .map(|&i| &self.decisions[i])
    }
}

fn dec_cache() -> &'static Mutex<HashMap<PathBuf, Arc<DecisionCatalog>>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<DecisionCatalog>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn empty_catalog() -> Arc<DecisionCatalog> {
    static EMPTY: OnceLock<Arc<DecisionCatalog>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(DecisionCatalog::default())))
}

/// Return the cached [`DecisionCatalog`] for `world.game_dir`.
pub fn decision_catalog_for_world(world: &World) -> Arc<DecisionCatalog> {
    if world.game_dir.as_os_str().is_empty() {
        return empty_catalog();
    }
    let key = world.game_dir.clone();
    if let Ok(guard) = dec_cache().lock() {
        if let Some(c) = guard.get(&key) {
            return Arc::clone(c);
        }
    }
    let loaded = match DecisionCatalog::load(&key) {
        Ok(c) => Arc::new(c),
        Err(_) => return empty_catalog(),
    };
    if let Ok(mut guard) = dec_cache().lock() {
        guard.entry(key).or_insert_with(|| Arc::clone(&loaded));
    }
    loaded
}

// ---------------------------------------------------------------------------
// Gate evaluation & decision runtime operations
// ---------------------------------------------------------------------------

fn build_exec_cfg(world: &World, catalog: &DecisionCatalog) -> ExecConfig {
    let mut cfg = ExecConfig::default();
    cfg.idea_trait_index = catalog.idea_trait_index.clone();
    cfg.known_tags = world.countries.keys().cloned().collect();
    if !world.focus_db.trees.is_empty() {
        cfg.focus_db = Some(world.focus_db.clone());
    }
    if !world.event_db.events.is_empty() {
        cfg.event_db = Some(world.event_db.clone());
    }
    cfg
}

fn eval_single_member_extra(
    doc: &Doc,
    idx: u32,
    key_l: &str,
    rt: &DecisionRuntimeState,
) -> Option<bool> {
    match key_l {
        "is_debug" | "is_ai" | "is_ironman" => {
            let want = ro_flag_yes(doc, idx).unwrap_or(true);
            Some(!want)
        }
        "has_decision" | "has_active_decision" => {
            let id = ro_text(doc, idx)?;
            let active = rt.active_timers.keys().any(|k| k.eq_ignore_ascii_case(&id));
            Some(active)
        }
        _ => None,
    }
}

/// Evaluate a decision trigger block (`allowed` / `visible` / `available`).
///
/// Combines world-aware [`TriggerCtx::eval_block`] (including scripted triggers
/// and `IdeaDb`), `is_debug`/`is_ai`/`has_decision` runtime checks, and
/// `exec::eval_trigger_public` fallback for `is_major`/`has_idea_with_trait`.
fn eval_gate_block(
    world: &World,
    catalog: &DecisionCatalog,
    rt: &DecisionRuntimeState,
    tag_u: &str,
    cfg: &ExecConfig,
    doc: &Doc,
    idx: u32,
) -> Option<bool> {
    // Fast pre-pass for `is_debug` / `is_ai` / `has_decision` that immediately falsify.
    let mut has_extra_only_keys = false;
    for rm in doc.members_ro(idx) {
        let Some(k) = rm.key else { continue };
        let kl = k.to_ascii_lowercase();
        if let Some(res) = eval_single_member_extra(doc, rm.idx, &kl, rt) {
            has_extra_only_keys = true;
            if !res {
                return Some(false);
            }
        }
    }

    let tctx = TriggerCtx {
        world,
        cfg,
        tag: tag_u.to_string(),
        scripted: catalog.scripted_triggers.as_ref(),
        state_scope: None,
        country_adjacency: None,
        idea_db: catalog.idea_db.as_ref(),
        from_tag: None,
    };

    if !has_extra_only_keys {
        let mut verdict = TriggerVerdict::default();
        if let Some(b) = tctx.eval_block(doc, idx, &mut verdict) {
            return Some(b);
        }
    }

    // Fallback: scratch CountryState with `exec::eval_trigger_public` and
    // per-member evaluation (handles `is_ai = no` combined with world triggers,
    // plus `has_idea_with_trait` / `is_major`).
    let mut scratch = world
        .countries
        .get(tag_u)
        .and_then(|c| c.state.clone())
        .unwrap_or_else(|| CountryState {
            tag: tag_u.to_string(),
            ..Default::default()
        });

    if !has_extra_only_keys {
        if let Some(b) = eval_trigger_public(&mut scratch, doc, idx, cfg) {
            return Some(b);
        }
    }

    let mut all_known = true;
    for m in doc.members(idx) {
        let Some(k) = m.key.as_deref() else { continue };
        let kl = k.to_ascii_lowercase();
        if let Some(b) = eval_single_member_extra(doc, m.idx, &kl, rt) {
            if !b {
                return Some(false);
            }
            continue;
        }
        match crate::exec::eval_one(&mut scratch, doc, &m, cfg) {
            Some(false) => return Some(false),
            Some(true) => continue,
            None => {}
        }
        // Try world-aware TriggerCtx for container sub-blocks (NOT/AND/OR/etc.)
        if matches!(kl.as_str(), "not" | "and" | "or" | "hidden_trigger" | "custom_trigger_tooltip")
            && doc.is_container(m.idx)
        {
            let mut v = TriggerVerdict::default();
            if let Some(b) = tctx.eval_block(doc, m.idx, &mut v) {
                let eff = if kl == "not" { !b } else { b };
                if !eff {
                    return Some(false);
                }
                continue;
            }
        }
        all_known = false;
    }
    if all_known {
        Some(true)
    } else {
        None
    }
}

fn decision_pp_cost(
    def: &DecisionDef,
    cat: Option<&DecisionCategoryDef>,
    st: Option<&CountryState>,
) -> f32 {
    let raw = def
        .cost
        .as_ref()
        .or_else(|| cat.and_then(|c| c.cost.as_ref()))
        .map(|e| e.eval(st))
        .unwrap_or(0.0);
    raw.max(0.0) as f32
}

fn decision_days(expr: Option<&NumExpr>, st: Option<&CountryState>) -> u32 {
    expr.map(|e| e.eval(st).max(0.0).round() as u32).unwrap_or(0)
}

fn evaluate_decision(
    world: &World,
    catalog: &DecisionCatalog,
    rt: &DecisionRuntimeState,
    tag_u: &str,
    cfg: &ExecConfig,
    def: &DecisionDef,
    st: Option<&CountryState>,
) -> Option<DecisionView> {
    if def.is_mission || def.is_targeted {
        return None;
    }
    if def.category.eq_ignore_ascii_case("debug_decisions") {
        return None;
    }

    let active_days_left = rt.active_timers.get(&def.id).copied();
    let cooldown_days_left = rt.cooldowns.get(&def.id).copied();

    // Already permanently taken and no longer active -> hidden.
    if def.fire_only_once && rt.taken_once.contains(&def.id) && active_days_left.is_none() {
        return None;
    }

    let doc = &catalog.docs[def.doc_id];

    // Decision `allowed` gate
    if let Some(aidx) = def.allowed_idx {
        if !matches!(
            eval_gate_block(world, catalog, rt, tag_u, cfg, doc, aidx),
            Some(true)
        ) {
            return None;
        }
    }

    // Decision `target_root_trigger` gate (if present)
    if let Some(tidx) = def.target_root_trigger_idx {
        if !matches!(
            eval_gate_block(world, catalog, rt, tag_u, cfg, doc, tidx),
            Some(true)
        ) {
            return None;
        }
    }

    // Decision `visible` gate (skip visibility filtering if currently active)
    if active_days_left.is_none() {
        if let Some(vidx) = def.visible_idx {
            if !matches!(
                eval_gate_block(world, catalog, rt, tag_u, cfg, doc, vidx),
                Some(true)
            ) {
                return None;
            }
        }
    }

    let cat = catalog.categories.get(&def.category);
    let pp_cost = decision_pp_cost(def, cat, st);
    let days_remove = decision_days(def.days_remove.as_ref(), st);
    let days_re_enable = decision_days(def.days_re_enable.as_ref(), st);
    let have_pp = st.map_or(0.0, |s| s.political_power);

    let (can_take, reason) = if let Some(days) = active_days_left {
        (false, Some(format!("Active ({days}d remaining)")))
    } else if def.fire_only_once && rt.taken_once.contains(&def.id) {
        (false, Some("Already taken".to_string()))
    } else if let Some(days) = cooldown_days_left {
        (false, Some(format!("Cooldown ({days}d remaining)")))
    } else {
        let avail = match def.available_idx {
            Some(av_idx) => eval_gate_block(world, catalog, rt, tag_u, cfg, doc, av_idx),
            None => Some(true),
        };
        match avail {
            Some(false) => (false, Some("Requirements not met".to_string())),
            None => (false, Some("Unverified requirement".to_string())),
            Some(true) => {
                if have_pp + 1e-6 < pp_cost as f64 {
                    (
                        false,
                        Some(format!("Requires {:.0} PP (have {:.0})", pp_cost, have_pp)),
                    )
                } else {
                    (true, None)
                }
            }
        }
    };

    Some(DecisionView {
        id: def.id.clone(),
        category: def.category.clone(),
        icon: def.icon.clone(),
        pp_cost,
        days_remove,
        days_re_enable,
        fire_only_once: def.fire_only_once,
        can_take,
        active_days_left,
        cooldown_days_left,
        reason,
    })
}

/// List all allowed and visible decisions for `tag` using the cached
/// [`DecisionCatalog`] for `world.game_dir`.
pub fn list_available_decisions(
    world: &World,
    rt: &DecisionRuntimeState,
    tag: &str,
) -> Vec<DecisionView> {
    let catalog = decision_catalog_for_world(world);
    list_available_decisions_with_catalog(world, rt, tag, &catalog)
}

/// List all allowed and visible decisions for `tag` using an explicit [`DecisionCatalog`].
pub fn list_available_decisions_with_catalog(
    world: &World,
    rt: &DecisionRuntimeState,
    tag: &str,
    catalog: &DecisionCatalog,
) -> Vec<DecisionView> {
    let tag_u = tag.to_ascii_uppercase();
    let Some(country) = world.countries.get(&tag_u) else {
        return Vec::new();
    };
    let st = country.state.as_ref();
    let cfg = build_exec_cfg(world, catalog);

    // Pre-evaluate category-level `allowed` and `visible` gates once per category.
    let mut cat_ok: HashMap<&str, bool> = HashMap::new();
    for (cname, cdef) in &catalog.categories {
        if cname.eq_ignore_ascii_case("debug_decisions") {
            cat_ok.insert(cname.as_str(), false);
            continue;
        }
        let cdoc = &catalog.docs[cdef.doc_id];
        let mut ok = true;
        if let Some(aidx) = cdef.allowed_idx {
            ok &= matches!(
                eval_gate_block(world, catalog, rt, &tag_u, &cfg, cdoc, aidx),
                Some(true)
            );
        }
        if ok {
            if let Some(vidx) = cdef.visible_idx {
                ok &= matches!(
                    eval_gate_block(world, catalog, rt, &tag_u, &cfg, cdoc, vidx),
                    Some(true)
                );
            }
        }
        cat_ok.insert(cname.as_str(), ok);
    }

    let mut out = Vec::new();
    for def in &catalog.decisions {
        if let Some(&ok) = cat_ok.get(def.category.as_str()) {
            if !ok {
                continue;
            }
        }
        if let Some(view) = evaluate_decision(world, catalog, rt, &tag_u, &cfg, def, st) {
            out.push(view);
        }
    }
    out
}

/// Execute `decision_id` for `tag` using the cached [`DecisionCatalog`].
pub fn take_decision(
    world: &mut World,
    rt: &mut DecisionRuntimeState,
    tag: &str,
    decision_id: &str,
) -> Result<(), String> {
    let catalog = decision_catalog_for_world(world);
    take_decision_with_catalog(world, rt, tag, decision_id, &catalog)
}

/// Execute `decision_id` for `tag` using an explicit [`DecisionCatalog`]:
/// validates `can_take`, deducts PP cost, runs `complete_effect`, and registers
/// `days_remove` timer / `days_re_enable` cooldown / `fire_only_once`.
pub fn take_decision_with_catalog(
    world: &mut World,
    rt: &mut DecisionRuntimeState,
    tag: &str,
    decision_id: &str,
    catalog: &DecisionCatalog,
) -> Result<(), String> {
    let tag_u = tag.to_ascii_uppercase();
    let def = catalog
        .get(decision_id)
        .ok_or_else(|| format!("Unknown decision: {decision_id}"))?;
    let cfg = build_exec_cfg(world, catalog);

    // Check category gate if category exists.
    if let Some(cdef) = catalog.categories.get(&def.category) {
        let cdoc = &catalog.docs[cdef.doc_id];
        if let Some(aidx) = cdef.allowed_idx {
            if !matches!(
                eval_gate_block(world, catalog, rt, &tag_u, &cfg, cdoc, aidx),
                Some(true)
            ) {
                return Err(format!("Decision category '{}' is not allowed", def.category));
            }
        }
        if let Some(vidx) = cdef.visible_idx {
            if !matches!(
                eval_gate_block(world, catalog, rt, &tag_u, &cfg, cdoc, vidx),
                Some(true)
            ) {
                return Err(format!("Decision category '{}' is not visible", def.category));
            }
        }
    }

    let view = {
        let country = world
            .countries
            .get(&tag_u)
            .ok_or_else(|| format!("Unknown country: {tag_u}"))?;
        let st = country
            .state
            .as_ref()
            .ok_or_else(|| format!("Country {tag_u} has no executed state"))?;
        evaluate_decision(world, catalog, rt, &tag_u, &cfg, def, Some(st))
            .ok_or_else(|| format!("Decision '{decision_id}' is not available or visible"))?
    };

    if !view.can_take {
        return Err(view
            .reason
            .unwrap_or_else(|| format!("Cannot take decision '{decision_id}'")));
    }

    // Deduct PP and run `complete_effect`.
    let doc = &catalog.docs[def.doc_id];
    let st = world
        .countries
        .get_mut(&tag_u)
        .and_then(|c| c.state.as_mut())
        .ok_or_else(|| format!("Country {tag_u} has no executed state"))?;
    st.political_power -= view.pp_cost as f64;
    if let Some(ce_idx) = def.complete_effect_idx {
        exec_effects(st, doc, ce_idx, &cfg);
    }
    if !st.decisions.iter().any(|d| d == &def.id) {
        st.decisions.push(def.id.clone());
    }

    // Register runtime tracking.
    if def.fire_only_once {
        rt.taken_once.insert(def.id.clone());
    }
    if view.days_remove > 0 {
        rt.active_timers.insert(def.id.clone(), view.days_remove);
    } else if view.days_re_enable > 0 && !def.fire_only_once {
        rt.cooldowns.insert(def.id.clone(), view.days_re_enable);
    }

    Ok(())
}

/// Advance all decision timers and cooldowns for `tag` by one day using the
/// cached [`DecisionCatalog`].
pub fn tick_decisions_day(world: &mut World, rt: &mut DecisionRuntimeState, tag: &str) {
    let catalog = decision_catalog_for_world(world);
    tick_decisions_day_with_catalog(world, rt, tag, &catalog);
}

/// Advance all decision timers and cooldowns for `tag` by one day using an
/// explicit [`DecisionCatalog`]: decrements cooldowns & active timers, runs
/// `remove_effect` on expiry, and starts `days_re_enable` cooldown if configured.
pub fn tick_decisions_day_with_catalog(
    world: &mut World,
    rt: &mut DecisionRuntimeState,
    tag: &str,
    catalog: &DecisionCatalog,
) {
    // 1. Decrement existing cooldowns; drop expired ones.
    let mut expired_cds = Vec::new();
    for (id, days) in rt.cooldowns.iter_mut() {
        if *days <= 1 {
            expired_cds.push(id.clone());
        } else {
            *days -= 1;
        }
    }
    for id in expired_cds {
        rt.cooldowns.remove(&id);
    }

    // 2. Decrement active timers; collect expired ones in deterministic sorted order.
    let mut expired_timers = Vec::new();
    for (id, days) in rt.active_timers.iter_mut() {
        if *days <= 1 {
            expired_timers.push(id.clone());
        } else {
            *days -= 1;
        }
    }
    expired_timers.sort();
    for id in &expired_timers {
        rt.active_timers.remove(id);
    }

    if expired_timers.is_empty() {
        return;
    }

    let tag_u = tag.to_ascii_uppercase();
    let cfg = build_exec_cfg(world, catalog);

    for id in expired_timers {
        let Some(def) = catalog.get(&id) else { continue };
        let doc = &catalog.docs[def.doc_id];
        let re_enable = if let Some(st) = world.countries.get_mut(&tag_u).and_then(|c| c.state.as_mut()) {
            if let Some(re_idx) = def.remove_effect_idx {
                exec_effects(st, doc, re_idx, &cfg);
            }
            decision_days(def.days_re_enable.as_ref(), Some(st))
        } else {
            decision_days(def.days_re_enable.as_ref(), None)
        };
        if re_enable > 0 && !def.fire_only_once {
            rt.cooldowns.insert(def.id.clone(), re_enable);
        }
    }
}
