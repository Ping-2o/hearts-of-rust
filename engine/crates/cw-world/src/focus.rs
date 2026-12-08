//! Focus trees (`common/national_focus/*.txt`) — the national
//! focus database (M2/M3: focus resolution for the timed-history
//! executor).
//!
//! Shipped shape (evidence: germany.txt et al.):
//! ```text
//! @tier1 = 20                          # local @-constant (engine
//!                                       # skips annotations; the
//!                                       # loader substitutes)
//! focus_tree = {
//!     id = german_focus
//!     country = { factor = 0 modifier = { add = 10 tag = GER } }
//!     initial_show_position = { x = 76 y = 0 }
//!     focus = { id = … icon = … prerequisite = { focus = A } … }
//! }
//! shared_focus = { id = … dynamic = yes … }   # standalone pool
//! ```
//! `prerequisite` blocks are AND-of-ORs: one block's multiple
//! `focus =` entries are alternatives.

use crate::exec::{CountryState, ExecConfig, StateFacts};
use crate::{par_map_indexed, ro_flag_yes, ro_text, GameDate, World};
use cw_parser::{Doc, Format};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// One focus (inline in a tree, or a shared_focus block).
#[derive(Clone, Debug, Default)]
pub struct Focus {
    pub id: String,
    pub icon: Option<String>,
    /// prerequisite blocks: AND of ORs (`[["A"], ["B","C"]]`).
    pub prerequisites: Vec<Vec<String>>,
    pub mutually_exclusive: Vec<String>,
    pub cost: Option<i64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub relative_position_id: Option<String>,
    pub dynamic: bool,
    /// Raw member indices (script kept unexecuted — S7 surface).
    pub available_idx: Option<u32>,
    /// `visible = {…}` — the second gate (an invisible focus is not
    /// shown at all; evaluated with the same trigger evaluator as
    /// `available`).
    pub visible_idx: Option<u32>,
    pub reward_idx: Option<u32>,
    /// `bypass = {…}` — auto-complete condition (114 uses in
    /// germany.txt alone).
    pub bypass_idx: Option<u32>,
    /// `ai_will_do = { base_factor / modifier blocks }` — the AI
    /// weight surface (session-41 decompile: CStrategicAI::
    /// UpdateFocusWeights consumes this per focus per day).
    pub ai_will_do_idx: Option<u32>,
    /// `cancel_if_invalid` (default false per wiki semantics — kept
    /// raw; the executor's gate reads it).
    pub cancel_if_invalid: Option<bool>,
    /// `continue_if_invalid`.
    pub continue_if_invalid: Option<bool>,
    /// `available_if_capitulated`.
    pub available_if_capitulated: Option<bool>,
    /// `historical_ai = yes` — the focus is on the historical path
    /// (with the historical-focus game rule on, the engine's AI
    /// weights these first; 4 uses in germany.txt).
    pub historical_ai: bool,
    /// `select_effect = {…}` (executed OnSelected — focus+0x328,
    /// session-46 evidence §4).
    pub select_effect_idx: Option<u32>,
    /// The focus's parsed document (docs arena index — the
    /// execution runtime holds the docs to run reward/select
    /// effects).
    pub doc_id: usize,
    /// The focus block's member index inside `doc_id`.
    pub block_idx: u32,
    /// Owning tree id (shared focuses: "shared").
    pub tree: String,
}

#[derive(Clone, Debug, Default)]
pub struct FocusTree {
    pub id: String,
    /// `country = { modifier = { tag = X } }` selections.
    pub countries: Vec<String>,
    /// `shared_focus = <id>` references — the shared blocks that
    /// join THIS tree's candidate surface (a country's candidates
    /// never include OTHER trees' shared focuses).
    pub shared_refs: Vec<String>,
    pub focuses: Vec<Focus>,
    pub file: String,
}

/// The full focus database: all trees + the shared-focus pool.
///
/// `docs` keeps the parsed focus documents alive: the runtime executes
/// `available`/`visible`/reward scripts out of them, and the UI
/// evaluates the same gates. It is `Arc`-shared so cloning the
/// database (World, ExecConfig, SimRuntime) stays cheap.
#[derive(Clone, Default)]
pub struct FocusDb {
    pub trees: Vec<FocusTree>,
    /// shared_focus blocks (id → focus; tree = "shared").
    pub shared: BTreeMap<String, Focus>,
    /// Parsed documents, indexed by [`Focus::doc_id`].
    pub docs: Arc<Vec<Doc>>,
}

impl std::fmt::Debug for FocusDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusDb")
            .field("trees", &self.trees)
            .field("shared", &self.shared)
            .field("docs", &self.docs.len())
            .finish()
    }
}

impl FocusDb {
    /// Resolve a focus id against the WHOLE surface (inline +
    /// shared) — the timed-history differential uses this.
    pub fn focus(&self, id: &str) -> Option<&Focus> {
        if let Some(f) = self.shared.get(id) {
            return Some(f);
        }
        self.trees
            .iter()
            .flat_map(|t| &t.focuses)
            .find(|f| f.id == id)
    }

    /// All focus ids (inline + shared).
    pub fn all_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.trees
            .iter()
            .flat_map(|t| t.focuses.iter().map(|f| f.id.clone()))
            .collect();
        v.extend(self.shared.keys().cloned());
        v
    }
}

/// Collect `@name = number` local constants from the RAW text.
/// The engine's parser skips annotation members (session-9
/// evidence), but the game substitutes them as values (e.g.
/// germany.txt `cost = @inner_circle_time_tier_1`) — so the loader
/// scans the text itself.
fn local_constants(data: &[u8]) -> BTreeMap<String, f64> {
    let mut m = BTreeMap::new();
    for raw_line in data.split(|&b| b == b'\n') {
        let mut s = raw_line;
        while let Some((&b, rest)) = s.split_first() {
            if b.is_ascii_whitespace() {
                s = rest;
            } else {
                break;
            }
        }
        if !s.starts_with(b"@") {
            continue;
        }
        let rest = String::from_utf8_lossy(&s[1..]);
        let Some(eq) = rest.find('=') else { continue };
        let name = rest[..eq].trim().to_string();
        let val: String = rest[eq + 1..]
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '.')
            .collect();
        if let Ok(v) = val.parse() {
            m.insert(name, v);
        }
    }
    m
}

/// Resolve a value that may be an `@constant` reference.
#[inline]
fn ro_at_value(doc: &Doc, idx: u32, consts: &BTreeMap<String, f64>) -> Option<f64> {
    if doc.nodes[idx as usize].lex == cw_parser::model::T_BARE {
        if let Some(s) = doc.val_str(idx) {
            if let Some(name) = s.strip_prefix('@') {
                return consts.get(name).copied();
            }
            return s.parse().ok();
        }
    }
    doc.val_num(idx)
}

fn parse_focus(
    doc: &Doc,
    idx: u32,
    consts: &BTreeMap<String, f64>,
    tree: &str,
    doc_id: usize,
) -> Focus {
    let mut f = Focus {
        tree: tree.into(),
        doc_id,
        block_idx: idx,
        ..Default::default()
    };
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        match k {
            "id" => f.id = ro_text(doc, m.idx).unwrap_or_default(),
            "icon" => {
                // icon may be a plain string or conditional blocks
                if let Some(s) = ro_text(doc, m.idx) {
                    f.icon = Some(s);
                }
            }
            "dynamic" => f.dynamic = ro_flag_yes(doc, m.idx).unwrap_or(false),
            "prerequisite" => {
                if doc.is_container(m.idx) {
                    let mut alts = Vec::new();
                    for c in doc.members_ro(m.idx) {
                        if c.key == Some("focus") {
                            if let Some(id) = ro_text(doc, c.idx) {
                                alts.push(id);
                            }
                        }
                    }
                    if !alts.is_empty() {
                        f.prerequisites.push(alts);
                    }
                }
            }
            "mutually_exclusive" => {
                if doc.is_container(m.idx) {
                    let mut mx = Vec::new();
                    for c in doc.members_ro(m.idx) {
                        if c.key == Some("focus") {
                            if let Some(id) = ro_text(doc, c.idx) {
                                mx.push(id);
                            }
                        }
                    }
                    f.mutually_exclusive = mx;
                }
            }
            "cost" => f.cost = ro_at_value(doc, m.idx, consts).map(|v| v as i64),
            "x" => f.x = ro_at_value(doc, m.idx, consts),
            "y" => f.y = ro_at_value(doc, m.idx, consts),
            "relative_position_id" => f.relative_position_id = ro_text(doc, m.idx),
            "available" => {
                if doc.is_container(m.idx) {
                    f.available_idx = Some(m.idx);
                }
            }
            "visible" => {
                if doc.is_container(m.idx) {
                    f.visible_idx = Some(m.idx);
                }
            }
            "completion_reward" => {
                if doc.is_container(m.idx) {
                    f.reward_idx = Some(m.idx);
                }
            }
            "bypass" => {
                if doc.is_container(m.idx) {
                    f.bypass_idx = Some(m.idx);
                }
            }
            "select_effect" => {
                if doc.is_container(m.idx) {
                    f.select_effect_idx = Some(m.idx);
                }
            }
            "ai_will_do" => {
                if doc.is_container(m.idx) {
                    f.ai_will_do_idx = Some(m.idx);
                }
            }
            "cancel_if_invalid" => {
                f.cancel_if_invalid = ro_flag_yes(doc, m.idx);
            }
            "continue_if_invalid" => {
                f.continue_if_invalid = ro_flag_yes(doc, m.idx);
            }
            "available_if_capitulated" => {
                f.available_if_capitulated = ro_flag_yes(doc, m.idx);
            }
            "historical_ai" => {
                f.historical_ai = ro_flag_yes(doc, m.idx).unwrap_or(false);
            }
            _ => {}
        }
    }
    f
}

fn parse_tree(
    doc: &Doc,
    idx: u32,
    consts: &BTreeMap<String, f64>,
    file: &str,
    doc_id: usize,
) -> FocusTree {
    let mut t = FocusTree { file: file.into(), ..Default::default() };
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        match k {
            "id" => t.id = ro_text(doc, m.idx).unwrap_or_default(),
            "country" => {
                if doc.is_container(m.idx) {
                    for c in doc.members_ro(m.idx) {
                        if c.key == Some("modifier") && doc.is_container(c.idx) {
                            for f in doc.members_ro(c.idx) {
                                if f.key == Some("tag") {
                                    if let Some(tag) = ro_text(doc, f.idx) {
                                        t.countries.push(tag);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "focus" => {
                if doc.is_container(m.idx) {
                    t.focuses.push(parse_focus(doc, m.idx, consts, &t.id, doc_id));
                }
            }
            "shared_focus" => {
                // tree-level reference: the shared block joins this tree
                if let Some(id) = ro_text(doc, m.idx) {
                    t.shared_refs.push(id);
                }
            }
            _ => {}
        }
    }
    t
}

fn load_focus_db_inner(game_dir: &Path, keep_docs: bool) -> Result<(FocusDb, Arc<Vec<Doc>>), String> {
    let dir = game_dir.join("common/national_focus");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files.sort(); // engine-faithful sorted-dir order (session 10)
    let per_file = par_map_indexed(
        &files,
        |doc_id, path| -> Result<(Vec<FocusTree>, Vec<(String, Focus)>, Option<Doc>), String> {
            let data = std::fs::read(path).map_err(|e| format!("{}", e))?;
            let parsed = cw_parser::text::parse(&data, 0)?;
            let doc = Doc {
                path: path.to_string_lossy().into_owned(),
                data,
                nodes: parsed.nodes,
                strkeys: parsed.strkeys,
                binkeys: Vec::new(),
                fmt: Format::Text,
                start: 0,
                tokens: cw_tokens::Tokens::default(),
            };
            let consts = local_constants(&doc.data);
            let fname = path.file_name().unwrap().to_string_lossy().into_owned();
            let mut trees = Vec::new();
            let mut shared = Vec::new();
            for m in doc.members_ro(doc.root()) {
                let Some(k) = m.key else { continue };
                match k {
                    "focus_tree" => {
                        if doc.is_container(m.idx) {
                            trees.push(parse_tree(&doc, m.idx, &consts, &fname, doc_id));
                        }
                    }
                    "shared_focus" | "joint_focus" => {
                        // joint_focus blocks (e.g. congo_shared.txt
                        // CONGO_* — cross-tree prerequisites from
                        // belgium.txt) are the JOINT national-focus
                        // layer (gamestate.cpp's own strings:
                        // "Wanting to add connection on a joint
                        // national focus …")
                        if doc.is_container(m.idx) {
                            let f = parse_focus(&doc, m.idx, &consts, "shared", doc_id);
                            shared.push((f.id.clone(), f));
                        }
                    }
                    _ => {}
                }
            }
            Ok((trees, shared, if keep_docs { Some(doc) } else { None }))
        },
    )?;
    let mut db = FocusDb::default();
    let mut docs = if keep_docs { Vec::with_capacity(files.len()) } else { Vec::new() };
    for (trees, shared, doc) in per_file {
        db.trees.extend(trees);
        for (id, f) in shared {
            db.shared.insert(id, f);
        }
        if let Some(d) = doc {
            docs.push(d);
        }
    }
    let docs = Arc::new(docs);
    db.docs = docs.clone();
    Ok((db, docs))
}

/// Load the whole focus database from `common/national_focus/`.
///
/// The parsed documents are retained inside [`FocusDb::docs`] (the UI
/// evaluates the same `available`/`visible` gates the runtime does).
pub fn load_focus_db(game_dir: &Path) -> Result<FocusDb, String> {
    Ok(load_focus_db_inner(game_dir, true)?.0)
}

/// Load the focus database + the parsed focus documents (the
/// execution runtime runs completion_reward / select_effect /
/// bypass blocks — it needs the docs).
pub fn load_focus_db_with_docs(game_dir: &Path) -> Result<(FocusDb, Arc<Vec<Doc>>), String> {
    load_focus_db_inner(game_dir, true)
}

impl World {
    /// The cross-country + state-facts snapshot the trigger evaluator
    /// needs (TAG-scope and state-scope triggers).
    ///
    /// This is the SAME snapshot `tick_day_for_player` installs into its
    /// `ExecConfig` each day and `execute_command` installs before a
    /// `SelectFocus`: one builder, so a command sees exactly what the
    /// daily pass would.
    pub fn scope_snapshot(&self) -> (BTreeMap<String, CountryState>, StateFacts) {
        let peers = self
            .countries
            .iter()
            .filter_map(|(t, c)| c.state.clone().map(|s| (t.clone(), s)))
            .collect();
        let facts = StateFacts {
            buildings: self
                .states
                .iter()
                .map(|(id, s)| (*id, s.buildings.clone()))
                .collect(),
            cores: self
                .states
                .iter()
                .map(|(id, s)| (*id, s.cores.clone()))
                .collect(),
        };
        (peers, facts)
    }

    /// Install the fresh day snapshot into `cfg` (peers + state facts).
    pub fn install_scope_snapshot(&self, cfg: &mut ExecConfig) {
        let (peers, facts) = self.scope_snapshot();
        cfg.peers = Some(Arc::new(peers));
        cfg.state_facts = Some(Arc::new(facts));
    }

    /// The trigger environment the focus panel uses to evaluate
    /// `available`/`visible`: the day snapshot plus the start-state
    /// defaults (the panel has no campaign DLC/date context).
    pub fn focus_gate_cfg(&self, date: Option<GameDate>) -> ExecConfig {
        let mut cfg = ExecConfig::default();
        self.install_scope_snapshot(&mut cfg);
        cfg.known_tags = self.countries.keys().cloned().collect();
        cfg.current_date = date;
        cfg
    }

    /// The first top-level member of focus gate block `idx` that
    /// evaluates explicitly false (the panel's "blocked: <trigger>"
    /// reason). Unknown members (None) are not reported as blockers.
    pub fn focus_gate_blocker(
        &self,
        doc_id: usize,
        st: &mut CountryState,
        idx: u32,
        cfg: &ExecConfig,
    ) -> Option<String> {
        let doc = self.focus_db.docs.get(doc_id)?;
        for m in doc.members_ro(idx) {
            let Some(k) = m.key else { continue };
            let one = [(k.to_string(), m.idx)];
            if matches!(crate::exec::eval_trigger_members(st, doc, &one, cfg), Some(false)) {
                return Some(k.to_string());
            }
        }
        None
    }
}
