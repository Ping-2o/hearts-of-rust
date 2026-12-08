//! S7 world trigger evaluator — the top census triggers (session 34)
//! evaluated against the full loaded world, per-class semantics from
//! the engine's own registry docs (analysis/trigger_registry.txt)
//! plus binary evidence.
//!
//! The per-country history executor (exec.rs) evaluates a country's
//! own triggers; THIS module adds the WORLD-AWARE half of the
//! surface measured across all shipped script:
//!
//! * `original_tag` / `tag` (200k+ uses), `has_cosmetic_tag`,
//!   `has_government` — identity & politics
//! * `exists`, `is_subject`, `is_subject_of`, `has_autonomy_state` —
//!   relations (the OVERLORD's history carries `set_autonomy`/
//!   `puppet`, so subject status is derived across countries)
//! * `has_war` / `has_war_with` — mirrored across both sides
//! * `is_in_faction_with`, `is_faction_leader` — factions (leader's
//!   `create_faction` + members' `add_to_faction`)
//! * `owns_state` / `controls_state` — state ownership (1936 start:
//!   controller == owner, the shipped history/states data)
//! * `has_idea`, `has_tech`, `has_country_flag`,
//!   `has_completed_focus`, `has_country_leader`, `check_variable`,
//!   `has_variable`, `has_guaranteed`, `has_dlc`, `has_start_date`,
//!   `always`, `NOT`, `AND`, `OR`
//!
//! Unknown triggers return `None` and are ledgered — the same
//! honesty rule as exec.rs.

use crate::exec::{as_bool, as_i64, as_text, ExecConfig};
use crate::World;
use cw_parser::model::Doc;
use cw_parser::reader::Member;
use cw_parser::Val;
use std::collections::BTreeMap;

/// Numeric comparison by engine operator.
fn cmp_op(have: f64, want: f64, op: cw_parser::reader::Op) -> bool {
    match op {
        cw_parser::reader::Op::GreaterThan => have > want,
        cw_parser::reader::Op::LessThan => have < want,
        _ => (have - want).abs() < 1e-9,
    }
}

/// A scripted-trigger catalog (common/scripted_triggers/*.txt):
/// `name = { <trigger body> }` at file top level. Parameterized
/// triggers (`$PARAM$`) inline too — parameter uses inside resolve to
/// unknown and are ledgered (honest).
pub struct ScriptedTriggers {
    files: Vec<Doc>,
    map: BTreeMap<String, (usize, u32)>,
}

impl ScriptedTriggers {
    pub fn load(dir: &std::path::Path) -> Result<ScriptedTriggers, String> {
        let mut files_list: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| format!("read {}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().map_or(false, |x| x == "txt"))
            .collect();
        files_list.sort();
        let mut files = Vec::new();
        let mut map = BTreeMap::new();
        for path in files_list {
            let data =
                std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let parsed = cw_parser::text::parse(&data, 0)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let doc = Doc {
                path: path.to_string_lossy().into_owned(),
                data,
                nodes: parsed.nodes,
                strkeys: parsed.strkeys,
                binkeys: Vec::new(),
                fmt: cw_parser::Format::Text,
                start: 0,
                tokens: cw_tokens::Tokens::default(),
            };
            let fi = files.len();
            for m in doc.members(0) {
                if let (Some(k), Val::Container(_)) = (&m.key, &m.val) {
                    map.entry(k.to_ascii_lowercase()).or_insert((fi, m.idx));
                }
            }
            files.push(doc);
        }
        Ok(ScriptedTriggers { files, map })
    }

    pub fn get(&self, name: &str) -> Option<(&Doc, u32)> {
        let (fi, idx) = self.map.get(&name.to_ascii_lowercase())?;
        Some((&self.files[*fi], *idx))
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// Evaluation context: the world + the config + the evaluated
/// country's tag.
pub struct TriggerCtx<'a> {
    pub world: &'a World,
    pub cfg: &'a ExecConfig,
    pub tag: String,
    /// The scripted-trigger catalog (inline resolution).
    pub scripted: Option<&'a ScriptedTriggers>,
    /// The active STATE scope (numeric keys `123 = {…}` inside
    /// trigger blocks — the state-scope triggers read this).
    pub state_scope: Option<i64>,
    /// Country adjacency (tag -> neighbor tags) for
    /// `any_neighbor_country` — built from the province graph by
    /// the caller (None = the iterator resolves unknown).
    pub country_adjacency: Option<&'a BTreeMap<String, std::collections::BTreeSet<String>>>,
    /// The ideas catalog (typed S5 view) for
    /// `has_allowed_idea_with_traits`.
    pub idea_db: Option<&'a crate::typed::IdeaDb>,
    /// The FROM scope link (event chains, licensed-designer flows).
    /// None = unknown (honestly ledgered) — the shipped idea gates
    /// use FROM only in the AAT licensed-designer runtime context.
    pub from_tag: Option<String>,
}

/// The result of evaluating a trigger block: `Some(bool)` or `None`
/// (unknown — at least one trigger unmodeled; `unknown` ledger says
/// which).
#[derive(Default, Debug)]
pub struct TriggerVerdict {
    pub unknown: BTreeMap<String, usize>,
}

impl TriggerCtx<'_> {
    fn country_state(&self, tag: &str) -> Option<&crate::exec::CountryState> {
        let t = tag.to_ascii_uppercase();
        self.world.countries.get(&t).and_then(|c| c.state.as_ref())
    }

    /// A child context scoped to another country (same world/config).
    fn child(&self, tag: impl Into<String>, state_scope: Option<i64>) -> TriggerCtx<'_> {
        TriggerCtx {
            world: self.world,
            cfg: self.cfg,
            tag: tag.into(),
            scripted: self.scripted,
            state_scope,
            country_adjacency: self.country_adjacency,
            idea_db: self.idea_db,
            from_tag: self.from_tag.clone(),
        }
    }

    /// `original_tag`/`tag`: the country's tag (cosmetic-tag
    /// independent).
    pub fn is_tag(&self, want: &str) -> bool {
        self.tag.eq_ignore_ascii_case(want)
    }

    /// War state, mirrored: either side's `wars_with`.
    pub fn has_war_with(&self, other: &str) -> bool {
        let other = other.to_ascii_uppercase();
        let mine = self
            .country_state(&self.tag)
            .map(|s| s.wars_with.contains(&other))
            .unwrap_or(false);
        let theirs = self
            .country_state(&other)
            .map(|s| s.wars_with.contains(&self.tag.to_ascii_uppercase()))
            .unwrap_or(false);
        mine || theirs
    }

    /// The overlord whose `subjects` map contains us, with the
    /// autonomy entry.
    pub fn overlord(&self) -> Option<(String, (String, Option<f64>))> {
        let me = self.tag.to_ascii_uppercase();
        for (tag, c) in &self.world.countries {
            let Some(st) = c.state.as_ref() else { continue };
            if let Some(entry) = st.subjects.get(&me) {
                return Some((tag.clone(), entry.clone()));
            }
        }
        None
    }

    pub fn is_subject(&self) -> bool {
        self.overlord().is_some()
    }

    /// Resolve a scope link (`event_target:NAME` or a bare saved name)
    /// through the current country's event-target store.
    pub fn resolve_event_target(&self, key: &str) -> Option<String> {
        let name = key
            .strip_prefix("event_target:")
            .or_else(|| key.strip_prefix("EVENT_TARGET:"))
            .unwrap_or(key);
        self.country_state(&self.tag)?
            .event_targets
            .get(&name.to_ascii_lowercase())
            .cloned()
    }

    pub fn has_autonomy_state(&self, want: &str) -> bool {
        self.overlord()
            .map(|(_, (auto, _))| auto.eq_ignore_ascii_case(want))
            .unwrap_or(false)
    }

    /// The faction leader tag of this country: itself if it created
    /// a faction, else its joined leader.
    pub fn faction_leader(&self) -> Option<String> {
        let st = self.country_state(&self.tag)?;
        if st.faction.is_some() {
            return Some(self.tag.to_ascii_uppercase());
        }
        st.faction_leader.clone()
    }

    pub fn is_in_faction_with(&self, other: &str) -> bool {
        let Some(mine) = self.faction_leader() else { return false };
        let other_tag = other.to_ascii_uppercase();
        let Some(theirs) = self
            .country_state(&other_tag)
            .map(|s| {
                if s.faction.is_some() {
                    Some(other_tag.clone())
                } else {
                    s.faction_leader.clone()
                }
            })
            .flatten()
        else {
            return false;
        };
        mine == theirs
    }

    pub fn owns_state(&self, state_id: i64) -> bool {
        self.world
            .states
            .get(&state_id)
            .and_then(|s| s.owner.as_deref())
            .map(|o| o.eq_ignore_ascii_case(&self.tag))
            .unwrap_or(false)
    }

    /// Evaluate ONE trigger member. `None` = unmodeled (ledgered by
    /// the caller through `v`).
    fn eval_one(&self, doc: &Doc, m: &Member, v: &mut TriggerVerdict) -> Option<bool> {
        let Some(key) = m.key.clone() else { return Some(true) };
        let kl = key.to_ascii_lowercase();
        match kl.as_str() {
            "original_tag" | "tag" => {
                let want = as_text(&m.val)?;
                Some(self.is_tag(&want))
            }
            "has_cosmetic_tag" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.cosmetic_tag.as_deref().map_or(false, |c| c.eq_ignore_ascii_case(&want)))
            }
            "has_government" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(
                    st.politics
                        .as_ref()
                        .map_or(false, |p| p.ruling_party.eq_ignore_ascii_case(&want)),
                )
            }
            "exists" => {
                // doc: Check if the current country exist —
                // `DEN = { exists = yes }`; with a value = another tag
                if let Some(b) = as_bool(&m.val) {
                    return Some(b);
                }
                let tag = as_text(&m.val)?;
                let want = tag.to_ascii_uppercase();
                Some(self.world.countries.contains_key(&want))
            }
            "is_subject" => {
                let want = as_bool(&m.val).unwrap_or(true);
                Some(self.is_subject() == want)
            }
            "is_subject_of" => {
                let want = as_text(&m.val)?;
                Some(self.overlord().map_or(false, |(o, _)| o.eq_ignore_ascii_case(&want)))
            }
            "has_autonomy_state" => {
                let want = as_text(&m.val)?;
                Some(self.has_autonomy_state(&want))
            }
            "has_war" => {
                let want = as_bool(&m.val).unwrap_or(true);
                let at_war = self
                    .country_state(&self.tag)
                    .map(|s| !s.wars_with.is_empty())
                    .unwrap_or(false)
                    || self.world.countries.values().any(|c| {
                        c.state.as_ref().map(|s| s.wars_with.contains(&self.tag)).unwrap_or(false)
                    });
                Some(at_war == want)
            }
            "has_war_with" => {
                let want = as_text(&m.val)?;
                Some(self.has_war_with(&want))
            }
            "is_faction_leader" => {
                let want = as_bool(&m.val).unwrap_or(true);
                Some(self.faction_leader().is_some() == want)
            }
            "is_in_faction_with" => {
                let want = as_text(&m.val)?;
                Some(self.is_in_faction_with(&want))
            }
            "owns_state" | "controls_state" => {
                // 1936 start: controller == owner (history/states
                // carries owner only)
                let id = as_i64(&m.val)?;
                Some(self.owns_state(id))
            }
            "has_idea" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.ideas.iter().any(|i| i.eq_ignore_ascii_case(&want)))
            }
            "has_tech" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.technologies.get(&want).copied().unwrap_or(0) > 0)
            }
            "has_country_flag" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.country_flags.contains(&want.to_ascii_lowercase()))
            }
            "has_completed_focus" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.completed_focuses.iter().any(|f| f.eq_ignore_ascii_case(&want)))
            }
            "has_country_leader" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(
                    st.created_leaders.iter().any(|l| {
                        l.name.as_deref().map_or(false, |n| n.eq_ignore_ascii_case(&want))
                    }),
                )
            }
            "has_variable" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.variables.contains_key(&want.to_ascii_lowercase()))
            }
            "has_guaranteed" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.guarantees.contains(&want.to_ascii_uppercase()))
            }
            "check_variable" => {
                // simplified scalar form: `check_variable = { var > N }`
                let st = self.country_state(&self.tag)?;
                if let Val::Container(_) = m.val {
                    let mut var = None;
                    let mut cmp = None;
                    let mut value = 0.0;
                    for f in doc.members(m.idx) {
                        match (&f.key, &f.val) {
                            (Some(k), Val::Bare(v)) if k.eq_ignore_ascii_case("var") => {
                                var = Some(v.clone())
                            }
                            (Some(k), Val::Bare(v))
                                if matches!(
                                    k.as_str(),
                                    "greater_than" | "less_than" | "equals" | "not_equals"
                                ) =>
                            {
                                cmp = Some(k.to_ascii_lowercase());
                                value = v.parse().unwrap_or(0.0);
                            }
                            _ => {}
                        }
                    }
                    let var = var?;
                    let have = st.variables.get(&var.to_ascii_lowercase()).copied().unwrap_or(0.0);
                    Some(match cmp.as_deref() {
                        Some("greater_than") => have > value,
                        Some("less_than") => have < value,
                        Some("equals") => have == value,
                        Some("not_equals") => have != value,
                        _ => false,
                    })
                } else {
                    None
                }
            }
            "has_dlc" => {
                let name = as_text(&m.val)?;
                Some(self.cfg.dlcs.contains(&name))
            }
            "has_start_date" => {
                // comparison form: the member's value is the date,
                // its operator the comparison (reader model)
                let d = as_text(&m.val).and_then(|s| crate::GameDate::parse(&s))?;
                match m.op {
                    cw_parser::reader::Op::LessThan => Some(self.cfg.start_date < d),
                    cw_parser::reader::Op::GreaterThan => Some(self.cfg.start_date > d),
                    cw_parser::reader::Op::Equal => Some(self.cfg.start_date == d),
                    _ => None,
                }
            }
            "is_historical_focus_on" => Some(self.cfg.historical_focus),
            // ---- START-STATE runtime classes (fresh campaign:
            // no in-play machinery has run — each verified against
            // the shipped data, see the per-case notes) ----
            "threat" | "has_added_tension_amount" => {
                // WORLD TENSION at a fresh campaign start: tension
                // is created only by in-play engine actions — the
                // effect registry contains NO tension-adding
                // effect (verified session 42) and no shipped
                // history block adds any → every contribution and
                // the global value are 0 at the start state.
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: f64 = text.parse().ok()?;
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => 0.0 > want,
                            cw_parser::reader::Op::LessThan => 0.0 < want,
                            _ => want.abs() < 1e-9,
                        })
                    }
                    _ => Some(true),
                }
            }
            "has_active_mission" => {
                // the mission machinery activates during play; no
                // missions exist at the start state
                let want = as_bool(&m.val).unwrap_or(true);
                Some(false == want)
            }
            "has_civil_war" => {
                // session-38 evidence: no revolutionary_tag ships
                // in ANY history file; the civil-war machinery
                // spawns during play (the SCW fires 1936.7 via
                // focuses — after both bookmarks) → false at the
                // start state
                let want = as_bool(&m.val).unwrap_or(true);
                Some(false == want)
            }
            "has_capitulated" => {
                // the capitulation flag is set ONLY by the
                // surrender machinery during in-play war
                // resolution; no history effect sets it and a
                // fresh campaign start has had no war resolution
                // (the sole active war, ITA-ETH, is unresolved at
                // 1936.1.1) → false for every country at the start
                // state
                let want = as_bool(&m.val).unwrap_or(true);
                Some(false == want)
            }
            "surrender_progress" => {
                // surrender progress accumulates during in-play
                // combat (the surrender machinery); 0 for every
                // country at a fresh start
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: f64 = text.parse().ok()?;
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => 0.0 > want,
                            cw_parser::reader::Op::LessThan => 0.0 < want,
                            _ => want.abs() < 1e-9,
                        })
                    }
                    _ => Some(true),
                }
            }
            "has_power_balance" => {
                // the BBA power-balance machinery activates
                // per-country during play (focuses/decisions); no
                // balance exists at a fresh start
                let want = as_bool(&m.val).unwrap_or(true);
                Some(false == want)
            }
            "is_ally_with" => {
                // shared faction OR my subject's overlord chain: the
                // base-game alliance = faction membership
                let want = as_text(&m.val)?;
                Some(self.is_in_faction_with(&want))
            }
            "num_subjects" => {
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: i64 = text.parse().ok()?;
                        let have = self
                            .country_state(&self.tag)
                            .map(|s| s.subjects.len() as i64)
                            .unwrap_or(0);
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want,
                            cw_parser::reader::Op::LessThan => have < want,
                            _ => have == want,
                        })
                    }
                    _ => None,
                }
            }
            "has_equipment" => {
                // `= { type = X size > N }` vs the START-STATE
                // stockpile — the accumulated
                // add_equipment_to_stockpile of the executed
                // history (the engine's start stockpile is exactly
                // what history adds; the census measured it)
                let Val::Container(_) = m.val else { return None };
                let st = self.country_state(&self.tag)?;
                let mut typ: Option<String> = None;
                let mut want: i64 = 0;
                let mut gt = false;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "type" => typ = as_text(&f.val),
                        Some(ref k) if k == "size" => {
                            want = as_i64(&f.val).unwrap_or(0);
                            gt = matches!(f.op, cw_parser::reader::Op::GreaterThan);
                        }
                        _ => {}
                    }
                }
                let Some(t) = typ else { return None };
                let have = st.equipment_stockpile.get(&t.to_ascii_lowercase()).copied().unwrap_or(0);
                Some(if gt { have > want } else { have >= want })
            }
            "divisions_in_state" => {
                // `= { state = N size > C }` — the country's OOB
                // divisions located in state N (OOB division
                // `location = <province>` → the state owning that
                // province; the start-state deployment)
                let Val::Container(_) = m.val else { return None };
                let mut sid: Option<i64> = None;
                let mut want: i64 = 0;
                let mut gt = false;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "state" => sid = as_i64(&f.val),
                        Some(ref k) if k == "size" => {
                            want = as_i64(&f.val).unwrap_or(0);
                            gt = matches!(f.op, cw_parser::reader::Op::GreaterThan);
                        }
                        _ => {}
                    }
                }
                let Some(want_sid) = sid else { return None };
                let Some(country) = self.world.countries.get(&self.tag.to_ascii_uppercase()) else {
                    return Some(false);
                };
                // province → state map (built on demand)
                let prov_state: std::collections::BTreeMap<i64, i64> = self
                    .world
                    .states
                    .values()
                    .flat_map(|s| s.provinces.iter().map(|p| (*p, s.id)))
                    .collect();
                let mut count: i64 = 0;
                for oob_ref in &country.oobs {
                    let Some(oob) = self.world.oobs.get(&oob_ref.name) else { continue };
                    for d in &oob.divisions {
                        if let Some(loc) = d.location {
                            if prov_state.get(&loc) == Some(&want_sid) {
                                count += 1;
                            }
                        }
                    }
                }
                Some(if gt { count > want } else { count >= want })
            }
            "has_wargoal_against" => {
                // the executed create_wargoal records (GER 1939:
                // take_state_focus vs POL)
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.wargoals.contains_key(&want.to_ascii_uppercase()))
            }
            "has_state_flag" => {
                // state-scope: the executed set_state_flag records
                // (BUL ships 6)
                let want = as_text(&m.val)?;
                let sid = self.state_scope?;
                Some(
                    self.country_state(&self.tag)
                        .map_or(false, |st| {
                            st.state_flags
                                .get(&sid)
                                .map_or(false, |f| f.contains(&want.to_ascii_lowercase()))
                        }),
                )
            }
            "state" => {
                // TWO shipped forms (session-42/45 evidence): in
                // EVENT/EFFECT context `state = N` is a parameter
                // (give_resource_rights, divisions_in_state —
                // those are leaves, never descended); in STATE
                // SCOPE it is the COMPARISON "the scoped state is
                // N" — shipped: `capital_scope = { state = 267 }`
                // (afghanistan.txt:1130)
                match &m.val {
                    Val::Bare(_) => {
                        let sid = as_i64(&m.val)?;
                        if self.state_scope.is_none() {
                            // outside a state scope this is a param
                            // position — honestly unknown
                            *v.unknown.entry(kl.clone()).or_default() += 1;
                            return None;
                        }
                        Some(self.state_scope == Some(sid))
                    }
                    _ => None,
                }
            }
            "is_owned_and_controlled_by" => {
                // state scope: owner == controller == TAG (1936
                // start: owner == controller everywhere)
                let want = as_text(&m.val)?;
                let sid = self.state_scope?;
                Some(
                    self.world
                        .states
                        .get(&sid)
                        .and_then(|s| s.owner.as_deref())
                        .map_or(false, |o| o.eq_ignore_ascii_case(&want)),
                )
            }
            "controls_province" => {
                // state scope: the state contains province N
                let pid = as_i64(&m.val)?;
                let sid = self.state_scope?;
                Some(
                    self.world
                        .states
                        .get(&sid)
                        .map_or(false, |s| s.provinces.contains(&pid)),
                )
            }
            "amount_research_slots" => {
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: i64 = text.parse().ok()?;
                        let have = self
                            .country_state(&self.tag)
                            .and_then(|s| s.research_slots)
                            .unwrap_or(2);
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want,
                            cw_parser::reader::Op::LessThan => have < want,
                            _ => have == want,
                        })
                    }
                    _ => None,
                }
            }
            "has_intelligence_agency" => {
                // the agency is created in-play (decisions/
                // missions); none exists at a fresh start
                let want = as_bool(&m.val).unwrap_or(true);
                Some(false == want)
            }
            "has_army_manpower" => {
                // the ARMY manpower = Σ division manpower = Σ over
                // the country's OOB divisions of Σ template-regiment
                // manpower (the shipped subunit defs carry
                // `manpower = N` — session-43 read into SubUnit).
                // The evaluator's start-state approximation: full
                // manpower, no attrition has run.
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: i64 = text.parse().ok()?;
                        let Some(country) = self.world.countries.get(&self.tag.to_ascii_uppercase()) else {
                            return Some(false);
                        };
                        // the template union across the country's OOB refs
                        let mut template_manpower =
                            std::collections::BTreeMap::<String, i64>::new();
                        for oob_name in &country.oobs {
                            if let Some(oob) = self.world.oobs.get(&oob_name.name) {
                                for t in &oob.templates {
                                    let mp: i64 = t
                                        .regiments
                                        .iter()
                                        .chain(&t.support)
                                        .map(|s| {
                                            self.world
                                                .subunits
                                                .get(&s.unit_type)
                                                .and_then(|u| u.manpower)
                                                .unwrap_or(0)
                                        })
                                        .sum();
                                    template_manpower
                                        .entry(t.name.to_ascii_lowercase())
                                        .or_insert(mp);
                                }
                            }
                        }
                        let mut army: i64 = 0;
                        for oob_name in &country.oobs {
                            if let Some(oob) = self.world.oobs.get(&oob_name.name) {
                                for d in &oob.divisions {
                                    army += template_manpower
                                        .get(&d.template.to_ascii_lowercase())
                                        .copied()
                                        .unwrap_or(0);
                                }
                            }
                        }
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => army > want,
                            cw_parser::reader::Op::LessThan => army < want,
                            _ => army == want,
                        })
                    }
                    _ => None,
                }
            }
            "is_power_balance_in_range" | "power_balance_value" => {
                // no power balance is instantiated at the start
                // state (the machinery is in-play) → out of range
                Some(false)
            }
            "resistance" => {
                // the LAR resistance value grows during play from
                // occupation dynamics; 0 at a fresh start (the
                // session-29 CState::DailyUpdate evidence: the
                // periodic seeded resistance tick starts from
                // zero and only targets OCCUPIED states — the
                // start state has owners, not occupiers)
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: f64 = text.parse().ok()?;
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => 0.0 > want,
                            cw_parser::reader::Op::LessThan => 0.0 < want,
                            _ => want.abs() < 1e-9,
                        })
                    }
                    _ => Some(true),
                }
            }
            // `date > 1936.1.1` — the CURRENT game date (the
            // start-state evaluation context = the bookmark date)
            "date" => {
                let d = as_text(&m.val).and_then(|s| crate::GameDate::parse(&s))?;
                Some(match m.op {
                    cw_parser::reader::Op::LessThan => self.cfg.start_date < d,
                    cw_parser::reader::Op::GreaterThan => self.cfg.start_date > d,
                    cw_parser::reader::Op::Equal => self.cfg.start_date == d,
                    _ => false,
                })
            }
            // ---- named engine triggers (sweep-measured surface) ----
            "has_doctrine" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.doctrines.iter().any(|d| d.eq_ignore_ascii_case(&want)))
            }
            "has_stability" | "has_war_support" => {
                // comparison form: op + value
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: f64 = text.parse().ok()?;
                        let st = self.country_state(&self.tag)?;
                        let have = if kl == "has_stability" {
                            st.stability.unwrap_or(0.5)
                        } else {
                            st.war_support.unwrap_or(0.5)
                        };
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want,
                            cw_parser::reader::Op::LessThan => have < want,
                            // the shipped grammar only carries = > <
                            // (session-6 GetToken evidence); treat the
                            // rest as equality
                            _ => have == want,
                        })
                    }
                    _ => None,
                }
            }
            "has_elections" => {
                let want = as_bool(&m.val).unwrap_or(true);
                let st = self.country_state(&self.tag)?;
                Some(
                    st.politics.as_ref().and_then(|p| p.elections_allowed).unwrap_or(false)
                        == want,
                )
            }
            "is_in_faction" => {
                let want = as_bool(&m.val).unwrap_or(true);
                Some(self.faction_leader().is_some() == want)
            }
            "country_exists" => {
                let want = as_text(&m.val)?;
                Some(self.world.countries.contains_key(&want.to_ascii_uppercase()))
            }
            "has_subject" => {
                let want = as_bool(&m.val).unwrap_or(true);
                let st = self.country_state(&self.tag)?;
                Some(!st.subjects.is_empty() == want)
            }
            "has_war_together_with" => {
                let want = as_text(&m.val)?;
                let other = want.to_ascii_uppercase();
                let st = self.country_state(&self.tag)?;
                Some(st.wars_with.iter().any(|w| {
                    self.has_war_with(w)
                        && self
                            .country_state(w)
                            .map(|s| s.wars_with.contains(&other))
                            .unwrap_or(false)
                }))
            }
            "hidden_trigger" | "custom_trigger_tooltip" | "hidden_append_to_tooltip" => {
                // transparent wrappers — evaluate the inner block
                let Val::Container(_) = m.val else { return None };
                self.eval_block(doc, m.idx, v)
            }
            "tooltip" => {
                // display-only element: never affects evaluation
                Some(true)
            }
            "has_global_flag" => {
                // global flags are world-level: any country's
                // `set_global_flag` record (executor field)
                let want = as_text(&m.val)?;
                Some(
                    self.world.countries.values().any(|c| {
                        c.state
                            .as_ref()
                            .map(|s| s.global_flags.contains(&want.to_ascii_lowercase()))
                            .unwrap_or(false)
                    }),
                )
            }
            "has_defensive_war" => {
                // someone declared war on us (their one-sided
                // wars_with contains us — the declare_war_on side)
                let want = as_bool(&m.val).unwrap_or(true);
                let defensive = self.world.countries.values().any(|c| {
                    c.state
                        .as_ref()
                        .map(|s| s.wars_with.contains(&self.tag.to_ascii_uppercase()))
                        .unwrap_or(false)
                });
                Some(defensive == want)
            }
            "has_dynamic_modifier" => {
                let st = self.country_state(&self.tag)?;
                match &m.val {
                    Val::Container(_) => {
                        let mut token = None;
                        for f in doc.members(m.idx) {
                            if f.key.as_deref().map(|k| k.eq_ignore_ascii_case("modifier")).unwrap_or(false) {
                                token = as_text(&f.val);
                            }
                        }
                        let want = token?;
                        Some(st.dynamic_modifiers.iter().any(|d| d.eq_ignore_ascii_case(&want)))
                    }
                    v2 => {
                        let want = as_text(v2)?;
                        Some(st.dynamic_modifiers.iter().any(|d| d.eq_ignore_ascii_case(&want)))
                    }
                }
            }
            "if" => {
                // `if = { limit = {L} <body> else = {…} }` inside a
                // trigger: (L && body) || (!L && else)
                let Val::Container(_) = m.val else { return None };
                let mut limit = Some(true);
                let mut body_members: Vec<Member> = Vec::new();
                let mut else_idx = None;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "limit" => limit = self.eval_block(doc, f.idx, v),
                        Some(ref k) if k == "else" => else_idx = Some(f.idx),
                        Some(ref k) if k == "else_if" => {} // rare inside gates
                        _ => body_members.push(f),
                    }
                }
                match limit {
                    Some(true) => {
                        let mut result = true;
                        for mm in &body_members {
                            result &= self.eval_one(doc, mm, v)?;
                        }
                        Some(result)
                    }
                    Some(false) => match else_idx {
                        Some(e) => self.eval_block(doc, e, v),
                        None => Some(true), // no else: contributes nothing
                    },
                    None => None,
                }
            }
            "else" | "else_if" => Some(true), // handled inside `if`
            // ---- event-scope links: THIS/ROOT = the evaluated
            // country (idea-gate / decision context); FROM = the
            // supplied chain link (licensed-designer/event flows)
            "from" => {
                let Some(from) = self.from_tag.clone() else {
                    *v.unknown.entry(kl.clone()).or_default() += 1;
                    return None;
                };
                if let Val::Container(_) = m.val {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: from,
                        scripted: self.scripted,
                        state_scope: self.state_scope,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: None,
                    };
                    let mut vv = TriggerVerdict::default();
                    let r = inner.eval_block(doc, m.idx, &mut vv);
                    for (k, n) in vv.unknown {
                        *v.unknown.entry(k).or_default() += n;
                    }
                    Some(r.unwrap_or(true))
                } else {
                    None
                }
            }
            "root" | "this" => {
                if let Val::Container(_) = m.val {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: self.tag.clone(),
                        scripted: self.scripted,
                        state_scope: self.state_scope,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    let r = inner.eval_block(doc, m.idx, &mut vv);
                    for (k, n) in vv.unknown {
                        *v.unknown.entry(k).or_default() += n;
                    }
                    Some(r.unwrap_or(true))
                } else {
                    None
                }
            }
            // ---- STATE-SCOPE triggers (numeric keys `123 = {…}`) ----
            "is_core_of" => {
                let want = as_text(&m.val)?;
                let Some(sid) = self.state_scope else {
                    *v.unknown.entry(kl.clone()).or_default() += 1;
                    return None;
                };
                Some(
                    self.world
                        .states
                        .get(&sid)
                        .map(|s| s.cores.iter().any(|c| c.eq_ignore_ascii_case(&want)))
                        .unwrap_or(false),
                )
            }
            "is_controlled_by" | "is_fully_controlled_by" | "has_full_control_of_state" => {
                let want = as_text(&m.val)?;
                // TWO forms: state-scope (value = a TAG) or
                // country-scope (value = a STATE ID — the dominant
                // focus-gate form: `has_full_control_of_state = 689`)
                if let Some(sid) = self.state_scope {
                    let full = kl != "is_controlled_by";
                    return Some(
                        self.world
                            .states
                            .get(&sid)
                            .and_then(|s| s.owner.as_deref())
                            .map(|o| {
                                o.eq_ignore_ascii_case(&want)
                                    && (!full
                                        || self
                                            .world
                                            .states
                                            .get(&sid)
                                            .map(|s| {
                                                s.cores.iter().any(|c| c.eq_ignore_ascii_case(o))
                                            })
                                            .unwrap_or(false))
                            })
                            .unwrap_or(false),
                    );
                }
                // country scope: the value is the state id
                let Ok(sid) = want.parse::<i64>() else {
                    *v.unknown.entry(kl.clone()).or_default() += 1;
                    return None;
                };
                let full = kl != "is_controlled_by";
                Some(
                    self.world
                        .states
                        .get(&sid)
                        .and_then(|s| s.owner.as_deref())
                        .map(|o| {
                            let owns = o.eq_ignore_ascii_case(&self.tag);
                            owns && (!full
                                || self.world.states.get(&sid).map_or(false, |s| {
                                    s.cores.iter().any(|c| c.eq_ignore_ascii_case(o))
                                }))
                        })
                        .unwrap_or(false),
                )
            }
            "is_capital" => {
                let want = as_bool(&m.val).unwrap_or(true);
                let Some(sid) = self.state_scope else {
                    *v.unknown.entry(kl.clone()).or_default() += 1;
                    return None;
                };
                let capital = self
                    .country_state(&self.tag)
                    .and_then(|s| s.capital);
                Some((capital == Some(sid)) == want)
            }
            "is_major" | "major" => {
                // set_major (the save's `major` member). The industry-based
                // promotion is the engine's implicit rule, unmodeled.
                let yes = as_bool(&m.val).unwrap_or(true);
                let st = self.country_state(&self.tag)?;
                Some(st.major.unwrap_or(false) == yes)
            }
            "has_character" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.roster.iter().any(|r| r.eq_ignore_ascii_case(&want)))
            }
            "has_trait" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                let leader = st.leader_traits.iter().any(|t| t.eq_ignore_ascii_case(&want));
                let roster = st.roster.iter().any(|id| {
                    self.world.characters.get(id).map_or(false, |c| {
                        c.roles
                            .iter()
                            .any(|r| r.traits.iter().any(|t| t.eq_ignore_ascii_case(&want)))
                    })
                });
                Some(leader || roster)
            }
            "has_idea_with_trait" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                let ideas = match self.cfg.idea_trait_index.get(&want.to_ascii_lowercase()) {
                    Some(v) => v,
                    None => return Some(false),
                };
                Some(
                    st.ideas
                        .iter()
                        .any(|held| ideas.iter().any(|i| i.eq_ignore_ascii_case(held))),
                )
            }
            "has_event_target" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.event_targets.contains_key(&want.to_ascii_lowercase()))
            }
            "is_claimed_by" => {
                // state scope: `is_claimed_by = TAG` — the country's
                // `add_state_claim` records (exec.rs `state_claims`).
                let want = as_text(&m.val)?;
                let Some(sid) = self.state_scope else {
                    *v.unknown.entry(kl.clone()).or_default() += 1;
                    return None;
                };
                Some(self.world.countries.values().any(|c| {
                    c.tag.eq_ignore_ascii_case(&want)
                        && c.state
                            .as_ref()
                            .map_or(false, |s| s.state_claims.contains(&sid))
                }))
            }
            // ---- any_* iterators ----
            "any_owned_state" => {
                // iterate the country's owned states, inner in
                // state scope
                let Val::Container(_) = m.val else { return None };
                for (sid, _) in self
                    .world
                    .states
                    .iter()
                    .filter(|(_, s)| {
                        s.owner.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&self.tag))
                    })
                {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: self.tag.clone(),
                        scripted: self.scripted,
                        state_scope: Some(*sid),
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                Some(false)
            }
            "any_controlled_state" | "any_state" | "any_core_state" | "all_state"
            | "all_core_state" | "all_owned_state" => {
                // state iterators over the whole map (controlled =
                // owner in 1936; core = the state is our core)
                let Val::Container(_) = m.val else { return None };
                let mut all = kl.starts_with("all");
                let mut any = false;
                let candidates: Vec<(i64, bool)> = self
                    .world
                    .states
                    .iter()
                    .map(|(sid, s)| {
                        let hit = match kl.as_str() {
                            "any_core_state" | "all_core_state" => {
                                s.cores.iter().any(|c| c.eq_ignore_ascii_case(&self.tag))
                            }
                            "any_controlled_state" => s
                                .owner
                                .as_deref()
                                .map_or(false, |o| o.eq_ignore_ascii_case(&self.tag)),
                            _ => true,
                        };
                        (*sid, hit)
                    })
                    .collect();
                for (sid, hit) in candidates {
                    if !hit {
                        continue;
                    }
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: self.tag.clone(),
                        scripted: self.scripted,
                        state_scope: Some(sid),
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => {
                            any = true;
                            if !all {
                                return Some(true);
                            }
                        }
                        Some(false) => {
                            if all {
                                all = false;
                                break;
                            }
                        }
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                if all {
                    Some(true)
                } else {
                    Some(any)
                }
            }
            "any_other_country" => {
                // any_country excluding self
                let Val::Container(_) = m.val else { return None };
                for tag in self.world.countries.keys() {
                    if tag.eq_ignore_ascii_case(&self.tag) {
                        continue;
                    }
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: tag.clone(),
                        scripted: self.scripted,
                        state_scope: None,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                Some(false)
            }
            "any_subject_country" => {
                let Val::Container(_) = m.val else { return None };
                let st = self.country_state(&self.tag)?;
                let subjects: Vec<String> = st.subjects.keys().cloned().collect();
                if subjects.is_empty() {
                    return Some(false);
                }
                for s in subjects {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: s,
                        scripted: self.scripted,
                        state_scope: None,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                Some(false)
            }
            "any_allied_country" | "all_allied_country" => {
                // faction members (allies)
                let Val::Container(_) = m.val else { return None };
                let Some(leader) = self.faction_leader() else { return Some(false) };
                let members: Vec<String> = self
                    .world
                    .countries
                    .keys()
                    .filter(|t| {
                        let c = &self.world.countries[*t];
                        let st = match c.state.as_ref() {
                            Some(s) => s,
                            None => return false,
                        };
                        st.faction.is_some() && t.eq_ignore_ascii_case(&leader)
                            || st.faction_leader.as_deref().map_or(false, |l| l == leader)
                    })
                    .cloned()
                    .collect();
                if members.is_empty() {
                    return Some(false);
                }
                let mut all = kl.starts_with("all");
                for tag in members {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag,
                        scripted: self.scripted,
                        state_scope: None,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => {
                            if !all {
                                return Some(true);
                            }
                        }
                        Some(false) => all = false,
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                Some(all)
            }
            "any_neighbor_country" => {
                let Val::Container(_) = m.val else { return None };
                let Some(adj) = self.country_adjacency else { return None };
                let Some(neighbors) = adj.get(&self.tag.to_ascii_uppercase()) else {
                    return Some(false);
                };
                for n in neighbors {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: n.clone(),
                        scripted: self.scripted,
                        state_scope: None,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                Some(false)
            }
            "any_enemy_country" => {
                let Val::Container(_) = m.val else { return None };
                let me = self.tag.to_ascii_uppercase();
                let enemies: Vec<String> = self
                    .world
                    .countries
                    .iter()
                    .filter(|(_, c)| {
                        c.state.as_ref().map(|s| s.wars_with.contains(&me)).unwrap_or(false)
                    })
                    .map(|(t, _)| t.clone())
                    .collect();
                if enemies.is_empty() {
                    return Some(false);
                }
                for e in enemies {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: e,
                        scripted: self.scripted,
                        state_scope: None,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                Some(false)
            }
            "has_war_with_major" => {
                // a MAJOR = the common/major countries list (the
                // tags with `major = yes` in the tag registry are
                // not in the shipped db — majors come from
                // common/bookmarks in base HOI4; resolved via the
                // bookmark's major list when present, else unknown)
                None
            }
            "has_country_leader_with_trait" => {
                let want = as_text(&m.val)?;
                Some(self.world.characters.values().any(|c| {
                    c.roles.iter().any(|r| r.traits.iter().any(|t| t.eq_ignore_ascii_case(&want)))
                        || c.name.eq_ignore_ascii_case(&want)
                }))
            }
            "has_allowed_idea_with_traits" | "has_available_idea_with_traits" => {
                // engine doc: "checks if country has allowed ideas
                // with specific traits more than limit" —
                // `{ idea = <slot> limit = N }`: counts the
                // currently-held ideas of that slot.
                let Val::Container(_) = m.val else { return None };
                let Some(idea_db) = self.idea_db else { return None };
                let st = self.country_state(&self.tag)?;
                let mut slot = None;
                let mut limit = 1i64;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "idea" => slot = as_text(&f.val),
                        Some(ref k) if k == "limit" => limit = as_i64(&f.val).unwrap_or(1),
                        _ => {}
                    }
                }
                let Some(slot) = slot else { return None };
                let mut count = 0i64;
                for held in &st.ideas {
                    for (slot_name, list) in idea_db.iter() {
                        if slot_name.eq_ignore_ascii_case(&slot)
                            && list.iter().any(|i| i.name.eq_ignore_ascii_case(held))
                        {
                            count += 1;
                        }
                    }
                }
                Some(count >= limit)
            }
            "num_of_military_factories" => {
                // `num_of_military_factories = N` / `<op> N`: sum
                // arms_factory levels across owned states
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: f64 = text.parse().ok()?;
                        let have: i64 = self
                            .world
                            .states
                            .values()
                            .filter(|s| {
                                s.owner.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&self.tag))
                            })
                            .map(|s| s.buildings.get("arms_factory").copied().unwrap_or(0))
                            .sum();
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want as i64,
                            cw_parser::reader::Op::LessThan => have < want as i64,
                            _ => have == want as i64,
                        })
                    }
                    _ => None,
                }
            }
            "num_of_controlled_states" => {
                // owned states count (`= N` / op form)
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: i64 = text.parse().ok()?;
                        let have = self
                            .world
                            .states
                            .values()
                            .filter(|s| {
                                s.owner.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&self.tag))
                            })
                            .count() as i64;
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want,
                            cw_parser::reader::Op::LessThan => have < want,
                            _ => have == want,
                        })
                    }
                    _ => None,
                }
            }
            "num_of_factories" | "num_of_controlled_factories" | "num_of_owned_factories"
            | "num_of_civilian_factories" | "num_of_naval_factories" => {
                // `= { type = industrial_complex size > N }` (the
                // focus-gate form) — building-level sums across
                // owned states
                let Val::Container(_) = m.val else { return None };
                let mut typ = "industrial_complex".to_string();
                let mut want: i64 = 0;
                let mut gt = false;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "type" || k == "building" => {
                            typ = as_text(&f.val).unwrap_or(typ)
                        }
                        Some(ref k) if k == "size" => {
                            want = as_i64(&f.val).unwrap_or(0);
                            gt = matches!(f.op, cw_parser::reader::Op::GreaterThan);
                        }
                        _ => {}
                    }
                }
                let have: i64 = self
                    .world
                    .states
                    .values()
                    .filter(|s| {
                        s.owner.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&self.tag))
                    })
                    .map(|s| s.buildings.get(&typ).copied().unwrap_or(0))
                    .sum();
                Some(if gt { have > want } else { have >= want })
            }
            "has_political_power" => {
                // op form vs the executed political_power
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: f64 = text.parse().ok()?;
                        let have = self
                            .country_state(&self.tag)
                            .map(|s| s.political_power)
                            .unwrap_or(0.0);
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want,
                            cw_parser::reader::Op::LessThan => have < want,
                            _ => have == want,
                        })
                    }
                    _ => None,
                }
            }
            "is_puppet" => {
                // a subject whose autonomy state is a puppet class
                let want = as_bool(&m.val).unwrap_or(true);
                let puppet = self.overlord().map_or(false, |(_, (auto, _))| {
                    auto.to_ascii_lowercase().contains("puppet")
                });
                Some(puppet == want)
            }
            "is_puppet_of" => {
                let want = as_text(&m.val)?;
                Some(
                    self.overlord().map_or(false, |(o, (auto, _))| {
                        o.eq_ignore_ascii_case(&want) && auto.to_ascii_lowercase().contains("puppet")
                    }),
                )
            }
            "has_country_leader_ideology" => {
                // the country's leader characters by ideology (the
                // character catalog: country_leader roles)
                let want = as_text(&m.val)?;
                let tag = self.tag.to_ascii_uppercase();
                Some(self.world.characters.values().any(|c| {
                    c.tag == tag
                        && c.roles.iter().any(|r| {
                            r.kind.eq_ignore_ascii_case("country_leader")
                                && r.ideology
                                    .as_deref()
                                    .map_or(false, |i| i.eq_ignore_ascii_case(&want))
                        })
                }))
            }
            "is_owned_by" | "is_controlled_by_root_or_subject" => {
                // STATE scope: owner comparison (1936: owner == controller)
                let want = as_text(&m.val)?;
                let sid = self.state_scope?;
                self.world.states.get(&sid).map_or(Some(false), |s| {
                    if kl == "is_owned_by" {
                        Some(
                            s.owner
                                .as_deref()
                                .map_or(false, |o| o.eq_ignore_ascii_case(&want)),
                        )
                    } else {
                        // controlled by root OR any subject of root
                        let root = self.tag.to_ascii_uppercase();
                        let own = s.owner.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&root));
                        let by_subject = self.world.countries.values().any(|c| {
                            c.state.as_ref().map_or(false, |st| {
                                st.subjects.contains_key(&root)
                                    && s.owner.as_deref().map_or(false, |o| o == &c.tag)
                            })
                        });
                        Some(own || by_subject)
                    }
                })
            }
            "is_on_continent" => {
                // state scope: any member province's continent
                let want = as_text(&m.val)?;
                let sid = self.state_scope?;
                Some(
                    self.world
                        .states
                        .get(&sid)
                        .map_or(false, |s| {
                            s.provinces.iter().any(|p| {
                                self.world
                                    .provinces
                                    .get(p)
                                    .map_or(false, |pr| {
                                        pr.continent
                                            .as_deref()
                                            .map_or(false, |n| n.eq_ignore_ascii_case(&want))
                                    })
                            })
                        }),
                )
            }
            "is_coastal" => {
                // state scope: any member province coastal
                let want = as_bool(&m.val).unwrap_or(true);
                let sid = self.state_scope?;
                let coastal = self
                    .world
                    .states
                    .get(&sid)
                    .map_or(false, |s| {
                        s.provinces.iter().any(|p| {
                            self.world.provinces.get(p).map_or(false, |pr| pr.coastal)
                        })
                    });
                Some(coastal == want)
            }
            "capital_scope" => {
                // scope to the capital state
                let Val::Container(_) = m.val else { return None };
                let capital = self.country_state(&self.tag).and_then(|s| s.capital)?;
                let inner = TriggerCtx {
                    world: self.world,
                    cfg: self.cfg,
                    tag: self.tag.clone(),
                    scripted: self.scripted,
                    state_scope: Some(capital),
                    country_adjacency: self.country_adjacency,
                    idea_db: self.idea_db,
                    from_tag: self.from_tag.clone(),
                };
                let mut vv = TriggerVerdict::default();
                let r = inner.eval_block(doc, m.idx, &mut vv);
                for (k, n) in vv.unknown {
                    *v.unknown.entry(k).or_default() += n;
                }
                Some(r.unwrap_or(true))
            }
            "owner" | "controller" => {
                // STATE scope → scope to the state's owner (1936:
                // owner == controller)
                let Val::Container(_) = m.val else { return None };
                let sid = self.state_scope?;
                let Some(owner) = self.world.states.get(&sid).and_then(|s| s.owner.clone()) else {
                    return Some(false);
                };
                let inner = TriggerCtx {
                    world: self.world,
                    cfg: self.cfg,
                    tag: owner,
                    scripted: self.scripted,
                    state_scope: None,
                    country_adjacency: self.country_adjacency,
                    idea_db: self.idea_db,
                    from_tag: self.from_tag.clone(),
                };
                let mut vv = TriggerVerdict::default();
                let r = inner.eval_block(doc, m.idx, &mut vv);
                for (k, n) in vv.unknown {
                    *v.unknown.entry(k).or_default() += n;
                }
                Some(r.unwrap_or(true))
            }
            "has_manpower" => {
                // the country's manpower = Σ owned states' manpower
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: i64 = text.parse().ok()?;
                        let have: i64 = self
                            .world
                            .states
                            .values()
                            .filter(|s| {
                                s.owner.as_deref().map_or(false, |o| o.eq_ignore_ascii_case(&self.tag))
                            })
                            .map(|s| s.manpower)
                            .sum();
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want,
                            cw_parser::reader::Op::LessThan => have < want,
                            _ => have == want,
                        })
                    }
                    _ => None,
                }
            }
            "overlord" => {
                // scope to the overlord (the subject's master)
                let Val::Container(_) = m.val else { return None };
                let Some((o, _)) = self.overlord() else { return Some(false) };
                let inner = TriggerCtx {
                    world: self.world,
                    cfg: self.cfg,
                    tag: o,
                    scripted: self.scripted,
                    state_scope: None,
                    country_adjacency: self.country_adjacency,
                    idea_db: self.idea_db,
                    from_tag: self.from_tag.clone(),
                };
                let mut vv = TriggerVerdict::default();
                let r = inner.eval_block(doc, m.idx, &mut vv);
                for (k, n) in vv.unknown {
                    *v.unknown.entry(k).or_default() += n;
                }
                Some(r.unwrap_or(true))
            }
            // ---- ideology-popularity comparisons (`communism > 0.4`
            // — the ideology name as a key inside country trigger
            // blocks checks that ideology's popularity) ----
            "democratic" | "communism" | "fascism" | "neutrality" => {
                match (&m.val, m.op) {
                    (Val::Bare(text), op) => {
                        let want: f64 = text.parse().ok()?;
                        let st = self.country_state(&self.tag)?;
                        let base = st.popularities.get(&kl).copied().unwrap_or(0.0);
                        let delta = st.popularity_deltas.get(&kl).copied().unwrap_or(0.0);
                        let have = base + delta;
                        Some(match op {
                            cw_parser::reader::Op::GreaterThan => have > want,
                            cw_parser::reader::Op::LessThan => have < want,
                            _ => (have - want).abs() < 1e-9,
                        })
                    }
                    _ => None,
                }
            }
            "any_country" => {
                // iterator over every country
                let Val::Container(_) = m.val else { return None };
                for tag in self.world.countries.keys() {
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: tag.clone(),
                        scripted: self.scripted,
                        state_scope: None,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    match inner.eval_block(doc, m.idx, &mut vv) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => {
                            for (k, n2) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n2;
                            }
                        }
                    }
                }
                Some(false)
            }
            "any_country_with_original_tag" => {
                // iterator over every country whose original tag matches:
                // `{ original_tag_to_check = ROM … }` (the selector is not a
                // trigger; the rest of the block evaluates in that country).
                let Val::Container(_) = m.val else { return None };
                let mut want = None;
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map_or(false, |k| {
                        k.eq_ignore_ascii_case("original_tag_to_check")
                            || k.eq_ignore_ascii_case("original_tag")
                    }) {
                        want = as_text(&f.val);
                    }
                }
                let Some(want) = want else { return None };
                for tag in self.world.countries.keys() {
                    if !tag.eq_ignore_ascii_case(&want) {
                        continue;
                    }
                    let inner = TriggerCtx {
                        world: self.world,
                        cfg: self.cfg,
                        tag: tag.clone(),
                        scripted: self.scripted,
                        state_scope: None,
                        country_adjacency: self.country_adjacency,
                        idea_db: self.idea_db,
                        from_tag: self.from_tag.clone(),
                    };
                    let mut vv = TriggerVerdict::default();
                    let mut ok = true;
                    for f in doc.members(m.idx) {
                        if f.key.as_deref().map_or(false, |k| {
                            k.eq_ignore_ascii_case("original_tag_to_check")
                                || k.eq_ignore_ascii_case("original_tag")
                        }) {
                            continue;
                        }
                        match inner.eval_one(doc, &f, &mut vv) {
                            Some(true) => {}
                            Some(false) => {
                                ok = false;
                                break;
                            }
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        return Some(true);
                    }
                    for (k, n2) in vv.unknown {
                        *v.unknown.entry(k).or_default() += n2;
                    }
                }
                Some(false)
            }
            "always" => Some(as_bool(&m.val).unwrap_or(true)),
            "not" => {
                let Val::Container(_) = m.val else { return None };
                let inner = self.eval_block(doc, m.idx, v)?;
                Some(!inner)
            }
            "and" => {
                let Val::Container(_) = m.val else { return None };
                let members: Vec<Member> = doc.members(m.idx).collect();
                let mut result = true;
                for mm in &members {
                    result &= self.eval_one(doc, mm, v)?;
                }
                Some(result)
            }
            "or" => {
                let Val::Container(_) = m.val else { return None };
                let members: Vec<Member> = doc.members(m.idx).collect();
                let mut any = false;
                let mut all_known = true;
                for mm in &members {
                    match self.eval_one(doc, mm, v) {
                        Some(true) => any = true,
                        Some(false) => {}
                        None => all_known = false,
                    }
                }
                if any {
                    Some(true)
                } else if all_known {
                    Some(false)
                } else {
                    None
                }
            }
            // ---- S7 coverage batch (fidelity/script-vm) ----
            // `count_triggers = { amount = N <trigger> … }`
            "count_triggers" => {
                let Val::Container(_) = m.val else { return Some(true) };
                let mut amount = 1i64;
                let mut count = 0i64;
                let mut unknown = false;
                let mut inner_v = TriggerVerdict::default();
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("amount")) {
                        amount = as_i64(&f.val).unwrap_or(1);
                        continue;
                    }
                    match self.eval_one(doc, &f, &mut inner_v) {
                        Some(true) => count += 1,
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                // unknown members are not true; if the threshold is
                // already met the answer is certain
                if count >= amount {
                    Some(true)
                } else if unknown {
                    for (k, n) in inner_v.unknown {
                        *v.unknown.entry(k).or_default() += n;
                    }
                    None
                } else {
                    Some(false)
                }
            }
            // `any_of = { … }` (OR over the members; the array-loop
            // form needs loop temporaries the world ctx does not
            // carry, so it stays honestly unknown).
            "any_of" => {
                let Val::Container(_) = m.val else { return Some(true) };
                let mut any = false;
                let mut unknown = false;
                for f in doc.members(m.idx) {
                    if f.key.as_deref().map_or(false, |k| {
                        matches!(k.to_ascii_lowercase().as_str(),
                            "array" | "value" | "index" | "tooltip")
                    }) {
                        continue;
                    }
                    match self.eval_one(doc, &f, v) {
                        Some(true) => any = true,
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                if any {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            // `is_guaranteed_by = TAG` (reverse guarantee index).
            "is_guaranteed_by" => {
                let want = as_text(&m.val)?;
                let me = self.tag.to_ascii_uppercase();
                Some(
                    self.world
                        .countries
                        .get(&want.to_ascii_uppercase())
                        .and_then(|c| c.state.as_ref())
                        .map_or(false, |s| s.guarantees.contains(&me)),
                )
            }
            // `is_claimed_by = TAG` (STATE scope; claim records).
            "is_claimed_by" => {
                let want = as_text(&m.val)?;
                let sid = self.state_scope?;
                let claimant = self.country_state(&want);
                Some(claimant.map_or(false, |c| {
                    c.state_claims.contains(&sid)
                        || c.claims_by.values().any(|s| s.contains(&sid))
                }))
            }
            // `is_neighbor_of = TAG` (controlled-territory adjacency).
            "is_neighbor_of" => {
                let want = as_text(&m.val)?;
                let Some(adj) = self.country_adjacency else { return None };
                let me = self.tag.to_ascii_uppercase();
                let other = want.to_ascii_uppercase();
                Some(
                    adj.get(&me).map_or(false, |n| n.contains(&other))
                        || adj.get(&other).map_or(false, |n| n.contains(&me)),
                )
            }
            // `any_country_with_original_tag = { original_tag_to_check = X … }`
            "any_country_with_original_tag" => {
                let Val::Container(_) = m.val else { return Some(true) };
                let mut want = None;
                let mut body: Vec<Member> = Vec::new();
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "original_tag_to_check" || k == "tag" => {
                            want = as_text(&f.val)
                        }
                        Some(ref k) if k == "tooltip" => {}
                        _ => body.push(f),
                    }
                }
                let Some(want) = want else { return None };
                let tags: Vec<String> = self
                    .world
                    .countries
                    .keys()
                    .filter(|t| t.eq_ignore_ascii_case(&want))
                    .cloned()
                    .collect();
                if tags.is_empty() {
                    return Some(false);
                }
                let mut unknown = false;
                for tag in tags {
                    let inner = self.child(tag, None);
                    let mut vv = TriggerVerdict::default();
                    let mut r = true;
                    for b in &body {
                        r &= match inner.eval_one(doc, b, &mut vv) {
                            Some(x) => x,
                            None => {
                                unknown = true;
                                false
                            }
                        };
                    }
                    for (k, n) in vv.unknown {
                        *v.unknown.entry(k).or_default() += n;
                    }
                    if r {
                        return Some(true);
                    }
                }
                if unknown {
                    None
                } else {
                    Some(false)
                }
            }
            // `all_other_country = { … }` / `all_country = { … }`
            "all_other_country" | "all_country" => {
                let Val::Container(_) = m.val else { return Some(true) };
                let tags: Vec<String> = self
                    .world
                    .countries
                    .keys()
                    .filter(|t| kl != "all_other_country" || !t.eq_ignore_ascii_case(&self.tag))
                    .cloned()
                    .collect();
                if tags.is_empty() {
                    return Some(true);
                }
                let mut unknown = false;
                for tag in tags {
                    let inner = self.child(tag, None);
                    let mut vv = TriggerVerdict::default();
                    let mut r = true;
                    for b in doc.members(m.idx) {
                        r &= match inner.eval_one(doc, &b, &mut vv) {
                            Some(x) => x,
                            None => {
                                unknown = true;
                                false
                            }
                        };
                    }
                    for (k, n) in vv.unknown {
                        *v.unknown.entry(k).or_default() += n;
                    }
                    if !r {
                        if unknown {
                            return None;
                        }
                        return Some(false);
                    }
                }
                Some(true)
            }
            // `has_event_target = NAME` (local or global).
            "has_event_target" => {
                let want = as_text(&m.val)?;
                let local = self
                    .country_state(&self.tag)
                    .map_or(false, |s| s.event_targets.keys().any(|k| k.eq_ignore_ascii_case(&want)));
                let global = self.world.countries.values().any(|c| {
                    c.state.as_ref().map_or(false, |s| {
                        s.global_event_targets.keys().any(|k| k.eq_ignore_ascii_case(&want))
                    })
                });
                Some(local || global)
            }
            // numeric comparisons against the executed country state.
            "command_power" | "fuel_ratio" | "has_army_experience" | "political_power_growth" => {
                let want = match &m.val {
                    Val::Bare(t) => t.parse::<f64>().ok()?,
                    v => as_i64(v)? as f64,
                };
                let st = self.country_state(&self.tag)?;
                let have = match kl.as_str() {
                    "command_power" => st.command_power,
                    "fuel_ratio" => st.fuel_ratio.unwrap_or(0.0),
                    "has_army_experience" => st.experience.get("army").copied().unwrap_or(0.0),
                    "political_power_growth" => st.political_power_growth,
                    _ => st.political_power,
                };
                Some(cmp_op(have, want, m.op))
            }
            // `has_opinion_modifier = { target = X modifier = Y }` / scalar.
            "has_opinion_modifier" => {
                let st = self.country_state(&self.tag)?;
                if let Val::Container(_) = m.val {
                    let mut target = None;
                    let mut modifier = None;
                    for f in doc.members(m.idx) {
                        match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                            Some(ref k) if k == "target" => target = as_text(&f.val),
                            Some(ref k) if k == "modifier" => modifier = as_text(&f.val),
                            _ => {}
                        }
                    }
                    let (Some(target), Some(modifier)) = (target, modifier) else { return None };
                    Some(
                        st.opinion_modifiers
                            .get(&target.to_ascii_uppercase())
                            .map_or(false, |s| {
                                s.iter().any(|x| x.eq_ignore_ascii_case(&modifier))
                            }),
                    )
                } else {
                    let want = as_text(&m.val)?;
                    Some(
                        st.opinion_modifiers
                            .values()
                            .any(|s| s.iter().any(|x| x.eq_ignore_ascii_case(&want))),
                    )
                }
            }
            // `has_opinion = { target = TAG value > N }`.
            "has_opinion" => {
                let Val::Container(_) = m.val else { return None };
                let st = self.country_state(&self.tag)?;
                let mut target = None;
                let mut want = None;
                let mut op = cw_parser::reader::Op::Equal;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "target" => target = as_text(&f.val),
                        Some(ref k) if k == "value" => {
                            want = as_i64(&f.val).map(|x| x as f64);
                            op = cw_parser::reader::Op::from_lexeme(f.op.lexeme());
                        }
                        _ => {}
                    }
                }
                let (Some(target), Some(want)) = (target, want) else { return None };
                let have = st.opinions.get(&target.to_ascii_uppercase()).copied().unwrap_or(0.0);
                Some(match op {
                    cw_parser::reader::Op::GreaterThan => have > want,
                    cw_parser::reader::Op::LessThan => have < want,
                    _ => (have - want).abs() < 1e-9,
                })
            }
            "has_non_aggression_pact_with" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.non_aggression_pacts.contains(&want.to_ascii_uppercase()))
            }
            "is_government_in_exile" => {
                let want = as_bool(&m.val).unwrap_or(true);
                let st = self.country_state(&self.tag)?;
                Some(st.government_in_exile == want)
            }
            // `has_character_flag = { flag = X }` / scalar.
            "has_character_flag" => {
                let want = match m.val {
                    Val::Container(_) => {
                        let mut flag = None;
                        for f in doc.members(m.idx) {
                            if f.key.as_deref().map_or(false, |k| k.eq_ignore_ascii_case("flag")) {
                                flag = as_text(&f.val);
                            }
                        }
                        flag?
                    }
                    ref v2 => as_text(v2)?,
                };
                let st = self.country_state(&self.tag)?;
                Some(
                    st.character_flags
                        .values()
                        .any(|s| s.iter().any(|x| x.eq_ignore_ascii_case(&want))),
                )
            }
            "has_decision" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.decisions.iter().any(|d| d.eq_ignore_ascii_case(&want)))
            }
            // `is_in_array = { array = A value = V }` / `{ A = V }`.
            "is_in_array" => {
                let Val::Container(_) = m.val else { return None };
                let st = self.country_state(&self.tag)?;
                let mut array: Option<String> = None;
                let mut value: Option<f64> = None;
                for f in doc.members(m.idx) {
                    match f.key.as_deref().map(|k| k.to_ascii_lowercase()) {
                        Some(ref k) if k == "array" => array = as_text(&f.val),
                        Some(ref k) if k == "value" => value = as_i64(&f.val).map(|x| x as f64),
                        Some(ref k) if array.is_none() => {
                            array = Some(k.clone());
                            value = as_i64(&f.val).map(|x| x as f64);
                        }
                        _ => {}
                    }
                }
                let (Some(array), Some(value)) = (array, value) else { return None };
                Some(st.array(&array).iter().any(|x| (*x - value).abs() < 1e-9))
            }
            // `has_state_category = X` (STATE scope).
            "has_state_category" => {
                let want = as_text(&m.val)?;
                let sid = self.state_scope?;
                Some(
                    self.world
                        .states
                        .get(&sid)
                        .map_or(false, |s| s.category.eq_ignore_ascii_case(&want)),
                )
            }
            "has_trait" => {
                let want = as_text(&m.val)?;
                let st = self.country_state(&self.tag)?;
                Some(st.leader_traits.iter().any(|t| t.eq_ignore_ascii_case(&want)))
            }
            _ => {
                // ids inside trigger blocks — the inner triggers
                // evaluate against that state) ----
                if let Ok(sid) = key.parse::<i64>() {
                    if self.world.states.contains_key(&sid) {
                        if let Val::Container(_) = m.val {
                            let inner = TriggerCtx {
                                world: self.world,
                                cfg: self.cfg,
                                tag: self.tag.clone(),
                                scripted: self.scripted,
                                state_scope: Some(sid),
                                country_adjacency: self.country_adjacency,
                                idea_db: self.idea_db,
                                from_tag: self.from_tag.clone(),
                            };
                            let mut vv = TriggerVerdict::default();
                            let r = inner.eval_block(doc, m.idx, &mut vv);
                            for (k, n) in vv.unknown {
                                *v.unknown.entry(k).or_default() += n;
                            }
                            return Some(r.unwrap_or(true));
                        }
                    }
                }
                // ---- scope keys: TAG = { … } (country-scoped
                // trigger blocks — NOR = {…}, den = {…}, …) ----
                let key_u = key.to_ascii_uppercase();
                // event-target scope link (`event_target:NAME = {…}`)
                let scope_tag = if self.world.countries.contains_key(&key_u) {
                    Some(key_u.clone())
                } else {
                    self.resolve_event_target(&key)
                };
                if let Some(scope_tag) = scope_tag {
                    if let Val::Container(_) = m.val {
                        let inner = TriggerCtx {
                            world: self.world,
                            cfg: self.cfg,
                            tag: scope_tag,
                            scripted: self.scripted,
                            state_scope: self.state_scope,
                            country_adjacency: self.country_adjacency,
                            idea_db: self.idea_db,
                            from_tag: self.from_tag.clone(),
                        };
                        let mut vv = TriggerVerdict::default();
                        let r = inner.eval_block(doc, m.idx, &mut vv);
                        for (k, n) in vv.unknown {
                            *v.unknown.entry(k).or_default() += n;
                        }
                        return Some(r.unwrap_or(true));
                    }
                }
                // ---- scripted triggers (inline resolution from
                // common/scripted_triggers) ----
                if let Some(scripted) = self.scripted {
                    if let Some((sdoc, sidx)) = scripted.get(&kl) {
                        return self.eval_block(sdoc, sidx, v);
                    }
                }
                *v.unknown.entry(kl).or_default() += 1;
                None
            }
        }
    }

    /// Evaluate a trigger BLOCK (implicit AND over members). An empty
    /// block is true (the engine's `limit = {}` passes).
    pub fn eval_block(&self, doc: &Doc, idx: u32, v: &mut TriggerVerdict) -> Option<bool> {
        let members: Vec<Member> = doc.members(idx).collect();
        if members.is_empty() {
            return Some(true);
        }
        let mut result = true;
        for m in &members {
            result &= self.eval_one(doc, m, v)?;
        }
        Some(result)
    }
}

/// S7 coverage batch tests (fidelity/script-vm) for the world-aware
/// trigger family, against a hand-built minimal world.
#[cfg(test)]
mod s7_coverage_tests {
    use super::*;
    use crate::{Country, CountryState, ExecConfig, State};
    use std::collections::{BTreeMap, BTreeSet};

    fn snippet(text: &str) -> (Doc, u32) {
        let data = format!("root = {{ {text} }}").into_bytes();
        let parsed = cw_parser::text::parse(&data, 0).unwrap();
        let doc = Doc {
            path: "inline".into(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        let idx = doc.members(0).next().map(|m| m.idx).expect("snippet container");
        (doc, idx)
    }

    fn test_world() -> World {
        let mut w = World::default();
        w.states.insert(
            64,
            State {
                id: 64,
                owner: Some("GER".into()),
                cores: vec!["GER".into()],
                category: "metropolis".into(),
                ..Default::default()
            },
        );
        let ger = CountryState {
            tag: "GER".into(),
            guarantees: ["POL".to_string()].into_iter().collect(),
            state_claims: [64].into_iter().collect(),
            event_targets: [("saved".to_string(), "GER".to_string())].into_iter().collect(),
            opinion_modifiers: [(
                "POL".to_string(),
                ["mod_x".to_string()].into_iter().collect(),
            )]
            .into_iter()
            .collect(),
            opinions: [("POL".to_string(), 25.0)].into_iter().collect(),
            ..Default::default()
        };
        let pol = CountryState { tag: "POL".into(), ..Default::default() };
        w.countries.insert(
            "GER".into(),
            Country { tag: "GER".into(), state: Some(ger), ..Default::default() },
        );
        w.countries.insert(
            "POL".into(),
            Country { tag: "POL".into(), state: Some(pol), ..Default::default() },
        );
        w
    }

    #[test]
    fn world_trigger_coverage() {
        let w = test_world();
        let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        adj.entry("GER".into()).or_default().insert("POL".into());
        let cfg = ExecConfig::default();
        let ctx = TriggerCtx {
            world: &w,
            cfg: &cfg,
            tag: "GER".into(),
            scripted: None,
            state_scope: None,
            country_adjacency: Some(&adj),
            idea_db: None,
            from_tag: None,
        };
        let check = |text: &str| -> Option<bool> {
            let (d, i) = snippet(text);
            let mut v = TriggerVerdict::default();
            ctx.eval_block(&d, i, &mut v)
        };
        assert_eq!(check("is_neighbor_of = POL"), Some(true));
        assert_eq!(check("is_neighbor_of = SOV"), Some(false));
        assert_eq!(check("is_claimed_by = GER"), None, "needs state scope");
        assert_eq!(check("has_state_category = metropolis"), None, "needs state scope");
        assert_eq!(check("has_opinion_modifier = { target = POL modifier = mod_x }"), Some(true));
        assert_eq!(check("has_opinion = { target = POL value > 20 }"), Some(true));
        assert_eq!(check("has_opinion = { target = POL value > 30 }"), Some(false));
        assert_eq!(check("has_event_target = saved"), Some(true));
        assert_eq!(check("all_other_country = { original_tag = POL }"), Some(true));
        assert_eq!(
            check("any_country_with_original_tag = { original_tag_to_check = POL original_tag = POL }"),
            Some(true)
        );
        assert_eq!(
            check("count_triggers = { amount = 2 is_neighbor_of = POL exists = yes }"),
            Some(true)
        );

        // state-scoped forms
        let state_ctx = TriggerCtx {
            world: &w,
            cfg: &cfg,
            tag: "GER".into(),
            scripted: None,
            state_scope: Some(64),
            country_adjacency: Some(&adj),
            idea_db: None,
            from_tag: None,
        };
        let check_state = |text: &str| -> Option<bool> {
            let (d, i) = snippet(text);
            let mut v = TriggerVerdict::default();
            state_ctx.eval_block(&d, i, &mut v)
        };
        assert_eq!(check_state("is_claimed_by = GER"), Some(true));
        assert_eq!(check_state("has_state_category = metropolis"), Some(true));

        // is_guaranteed_by reads the guarantor's state
        let pol_ctx = TriggerCtx {
            world: &w,
            cfg: &cfg,
            tag: "POL".into(),
            scripted: None,
            state_scope: None,
            country_adjacency: Some(&adj),
            idea_db: None,
            from_tag: None,
        };
        let (d, i) = snippet("is_guaranteed_by = GER");
        let mut v = TriggerVerdict::default();
        assert_eq!(pol_ctx.eval_block(&d, i, &mut v), Some(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Country, CountryState, State};

    fn doc(src: &str) -> Doc {
        let data = src.as_bytes().to_vec();
        let parsed = cw_parser::text::parse(&data, 0).expect("test script parses");
        Doc {
            path: "<test>".into(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        }
    }

    fn eval(
        world: &World,
        cfg: &ExecConfig,
        tag: &str,
        state_scope: Option<i64>,
        src: &str,
    ) -> Option<bool> {
        let d = doc(src);
        let m = d.members(0).next().expect("one member");
        let ctx = TriggerCtx {
            world,
            cfg,
            tag: tag.to_string(),
            scripted: None,
            state_scope,
            country_adjacency: None,
            idea_db: None,
            from_tag: None,
        };
        let mut verdict = TriggerVerdict::default();
        ctx.eval_one(&d, &m, &mut verdict)
    }

    fn state(tag: &str, claims: &[i64], major: bool, roster: &[&str]) -> CountryState {
        CountryState {
            tag: tag.to_string(),
            major: Some(major),
            roster: roster.iter().map(|s| s.to_string()).collect(),
            state_claims: claims.iter().copied().collect(),
            ..Default::default()
        }
    }

    #[test]
    fn major_character_and_trait_triggers_use_start_state() {
        let mut world = World::default();
        let mut ger = state("GER", &[], true, &["GER_adolf_hitler"]);
        ger.leader_traits.insert("GER_der_fuhrer".into());
        world.countries.insert(
            "GER".into(),
            Country { tag: "GER".into(), state: Some(ger), ..Default::default() },
        );
        let cfg = ExecConfig::default();

        assert_eq!(eval(&world, &cfg, "GER", None, "is_major = yes"), Some(true));
        assert_eq!(eval(&world, &cfg, "GER", None, "major = no"), Some(false));
        assert_eq!(
            eval(&world, &cfg, "GER", None, "has_character = GER_adolf_hitler"),
            Some(true)
        );
        assert_eq!(
            eval(&world, &cfg, "GER", None, "has_character = GER_erwin_rommel"),
            Some(false)
        );
        assert_eq!(
            eval(&world, &cfg, "GER", None, "has_trait = GER_der_fuhrer"),
            Some(true)
        );
    }

    #[test]
    fn idea_trait_and_state_claim_triggers_resolve() {
        let mut world = World::default();
        let mut ger = state("GER", &[], false, &[]);
        ger.ideas.push("GER_reichsbank".into());
        world.countries.insert(
            "GER".into(),
            Country { tag: "GER".into(), state: Some(ger), ..Default::default() },
        );
        let mut fra = state("FRA", &[51], false, &[]);
        fra.state_claims.insert(51);
        world.countries.insert(
            "FRA".into(),
            Country { tag: "FRA".into(), state: Some(fra), ..Default::default() },
        );
        world.states.insert(51, State { id: 51, ..Default::default() });

        let mut cfg = ExecConfig::default();
        cfg.idea_trait_index
            .insert("economic_advisor".into(), ["GER_reichsbank".to_string()].into());

        assert_eq!(
            eval(&world, &cfg, "GER", None, "has_idea_with_trait = economic_advisor"),
            Some(true)
        );
        assert_eq!(
            eval(&world, &cfg, "GER", None, "has_idea_with_trait = political_advisor"),
            Some(false)
        );
        assert_eq!(eval(&world, &cfg, "GER", Some(51), "is_claimed_by = FRA"), Some(true));
        assert_eq!(eval(&world, &cfg, "GER", Some(51), "is_claimed_by = ENG"), Some(false));
        assert_eq!(eval(&world, &cfg, "GER", None, "is_claimed_by = FRA"), None);
    }

    #[test]
    fn event_target_scope_links_resolve_saved_targets() {
        let mut world = World::default();
        let ger = CountryState {
            tag: "GER".into(),
            event_targets: [("china".to_string(), "CHI".to_string())].into(),
            ..Default::default()
        };
        world.countries.insert(
            "GER".into(),
            Country { tag: "GER".into(), state: Some(ger), ..Default::default() },
        );
        let chi = CountryState {
            tag: "CHI".into(),
            politics: Some(crate::exec::PoliticsState {
                ruling_party: "communism".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        world.countries.insert(
            "CHI".into(),
            Country { tag: "CHI".into(), state: Some(chi), ..Default::default() },
        );
        let cfg = ExecConfig::default();
        assert_eq!(
            eval(
                &world,
                &cfg,
                "GER",
                None,
                "event_target:china = { has_government = communism }"
            ),
            Some(true)
        );
        assert_eq!(
            eval(&world, &cfg, "GER", None, "event_target:china = { has_government = fascism }"),
            Some(false)
        );
        assert_eq!(eval(&world, &cfg, "GER", None, "has_event_target = china"), Some(true));
        assert_eq!(eval(&world, &cfg, "GER", None, "has_event_target = japan"), Some(false));

        // the saving effect stores the current scope's tag
        let d = doc("save_event_target_as = my_target");
        let mut st = CountryState { tag: "GER".into(), ..Default::default() };
        crate::exec::exec_effects(&mut st, &d, 0, &cfg);
        assert_eq!(st.event_targets.get("my_target").map(String::as_str), Some("GER"));
    }

    #[test]
    fn any_country_with_original_tag_scopes_to_the_tag() {
        let mut world = World::default();
        for (tag, party) in [("GER", "fascism"), ("FRA", "democratic")] {
            let st = CountryState {
                tag: tag.to_string(),
                politics: Some(crate::exec::PoliticsState {
                    ruling_party: party.to_string(),
                    ..Default::default()
                }),
                ..Default::default()
            };
            world.countries.insert(
                tag.into(),
                Country { tag: tag.into(), state: Some(st), ..Default::default() },
            );
        }
        let cfg = ExecConfig::default();
        assert_eq!(
            eval(
                &world,
                &cfg,
                "GER",
                None,
                "any_country_with_original_tag = { original_tag_to_check = FRA has_government = democratic }"
            ),
            Some(true)
        );
        assert_eq!(
            eval(
                &world,
                &cfg,
                "GER",
                None,
                "any_country_with_original_tag = { original_tag_to_check = FRA has_government = fascism }"
            ),
            Some(false)
        );
    }
}
