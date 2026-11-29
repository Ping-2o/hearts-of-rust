//! The event database (`events/*.txt` — 121 shipped files).
//!
//! Shipped shape (evidence: Germany.txt et al.):
//! ```text
//! add_namespace = germany
//! country_event = {
//!     id = germany.4
//!     title = germany.4.t     # loc keys
//!     desc  = germany.4.d
//!     picture = GFX_…
//!     is_triggered_only = yes
//!     fire_only_once = yes    # once per campaign
//!     hidden = yes | major = yes
//!     mean_time_to_happen = { … }
//!     trigger = { … }         # script (S7 surface, kept raw)
//!     immediate = { … }
//!     option = { … }          # 1..n
//! }
//! ```
//! Event kinds measured across the shipped db: country_event
//! (5751), news_event (669), unit_leader_event (32),
//! operative_leader_event (7), state_event (6); namespaces: 377
//! `add_namespace` declarations.

use crate::{par_map_indexed, ro_flag_yes, ro_text};
use cw_parser::{Doc, Format};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct GameEvent {
    pub id: String,
    /// Block kind (`country_event`, `news_event`, …).
    pub kind: String,
    pub file: String,
    pub is_triggered_only: bool,
    pub fire_only_once: bool,
    pub hidden: bool,
    pub major: bool,
    /// Raw script member indices (S7 surface — kept unexecuted).
    pub allowed_idx: Option<u32>,
    pub trigger_idx: Option<u32>,
    pub mtth_idx: Option<u32>,
    pub immediate_idx: Option<u32>,
    pub options: Vec<u32>,
    /// The event's parsed document (docs arena index — the firing
    /// runtime holds the docs; effect execution needs them).
    pub doc_id: usize,
    /// The event block's member index inside `doc_id`.
    pub block_idx: u32,
}

#[derive(Clone, Debug, Default)]
pub struct EventDb {
    pub namespaces: BTreeSet<String>,
    pub events: BTreeMap<String, GameEvent>,
}

impl EventDb {
    pub fn get(&self, id: &str) -> Option<&GameEvent> {
        self.events.get(id)
    }
}

const EVENT_KINDS: &[&str] = &[
    "country_event",
    "news_event",
    "unit_leader_event",
    "operative_leader_event",
    "state_event",
];

fn parse_event(doc: &Doc, idx: u32, kind: &str, file: &str, doc_id: usize) -> GameEvent {
    let mut e = GameEvent {
        kind: kind.into(),
        file: file.into(),
        doc_id,
        block_idx: idx,
        ..Default::default()
    };
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        match k {
            "id" => e.id = ro_text(doc, m.idx).unwrap_or_default(),
            "is_triggered_only" => {
                e.is_triggered_only = ro_flag_yes(doc, m.idx).unwrap_or(false);
            }
            "fire_only_once" => {
                e.fire_only_once = ro_flag_yes(doc, m.idx).unwrap_or(false);
            }
            "hidden" => e.hidden = ro_flag_yes(doc, m.idx).unwrap_or(false),
            "major" => e.major = ro_flag_yes(doc, m.idx).unwrap_or(false),
            "allowed" | "trigger" | "mean_time_to_happen" | "immediate" => {
                if doc.is_container(m.idx) {
                    let slot = match k {
                        "allowed" => &mut e.allowed_idx,
                        "trigger" => &mut e.trigger_idx,
                        "mean_time_to_happen" => &mut e.mtth_idx,
                        _ => &mut e.immediate_idx,
                    };
                    *slot = Some(m.idx);
                }
            }
            "option" => {
                if doc.is_container(m.idx) {
                    e.options.push(m.idx);
                }
            }
            _ => {}
        }
    }
    e
}

fn load_event_db_inner(game_dir: &Path, keep_docs: bool) -> Result<(EventDb, Vec<Doc>), String> {
    let dir = game_dir.join("events");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map_or(false, |x| x == "txt"))
        .collect();
    files.sort(); // engine-faithful sorted-dir order (session 10)
    let per_file = par_map_indexed(
        &files,
        |doc_id, path| -> Result<(Vec<String>, Vec<GameEvent>, Option<Doc>), String> {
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
            let fname = path.file_name().unwrap().to_string_lossy().into_owned();
            let mut namespaces = Vec::new();
            let mut events = Vec::new();
            for m in doc.members_ro(doc.root()) {
                let Some(k) = m.key else { continue };
                if k == "add_namespace" {
                    if let Some(ns) = ro_text(&doc, m.idx) {
                        namespaces.push(ns);
                    }
                    continue;
                }
                if EVENT_KINDS.contains(&k) && doc.is_container(m.idx) {
                    let e = parse_event(&doc, m.idx, k, &fname, doc_id);
                    if !e.id.is_empty() {
                        events.push(e);
                    }
                }
            }
            Ok((namespaces, events, if keep_docs { Some(doc) } else { None }))
        },
    )?;
    let mut db = EventDb::default();
    let mut docs = if keep_docs { Vec::with_capacity(files.len()) } else { Vec::new() };
    for (namespaces, events, doc) in per_file {
        db.namespaces.extend(namespaces);
        for e in events {
            db.events.insert(e.id.clone(), e);
        }
        if let Some(d) = doc {
            docs.push(d);
        }
    }
    Ok((db, docs))
}

/// Load the event database from `<game>/events/` — WITHOUT the
/// parsed docs (the static surface only).
pub fn load_event_db(game_dir: &Path) -> Result<EventDb, String> {
    Ok(load_event_db_inner(game_dir, false)?.0)
}

/// Load the event database + the parsed event documents (the
/// firing runtime needs the docs to execute immediate/option
/// blocks — the engine keeps the CEvent's parsed script for the
/// same reason).
pub fn load_event_db_with_docs(game_dir: &Path) -> Result<(EventDb, Vec<Doc>), String> {
    load_event_db_inner(game_dir, true)
}
