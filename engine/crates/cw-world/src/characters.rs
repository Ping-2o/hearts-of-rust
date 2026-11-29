//! The character catalog (`common/characters/*.txt`, 230 files) —
//! recruitable country leaders, advisors, corps commanders, field
//! marshals, navy leaders.
//!
//! Shape (measured across all files — role counts: advisor 1,170,
//! country_leader 664, corps_commander 447, field_marshal 85,
//! navy_leader 86, ace 1):
//!
//! ```text
//! GER_adolf_hitler = {
//!     name = GER_adolf_hitler                  # loc key
//!     portraits = { civilian = { large = GFX_… } }
//!     country_leader = { ideology = nazism traits = { … } expire … }
//! }
//! GER_erwin_rommel = {
//!     name = …  portraits = { army = { … } }
//!     advisor = { slot = high_command  idea_token = …  ledger = army
//!                 allowed = { original_tag = GER } }
//!     corps_commander = { traits = { … } skill = 4 attack_skill = 4
//!                         defense_skill = 3 planning_skill = 4
//!                         logistics_skill = 2 legacy_id = 1 }
//! }
//! ```
//!
//! Trigger/effect blocks inside roles (`allowed`, `visible`,
//! `available`, `ai_will_do`) are stored as raw member-key lists —
//! evaluation is S7 work.

use crate::{par_map_indexed, ro_text, text_doc, Error};
use cw_parser::model::Doc;
use std::collections::BTreeMap;
use std::path::Path;

/// One character portrait set: role (civilian/army/navy/…) →
/// size (large/small) → GFX key.
pub type Portraits = BTreeMap<String, BTreeMap<String, String>>;

/// A character role.
#[derive(Clone, Debug, Default)]
pub struct CharRole {
    /// Role kind (`country_leader`, `advisor`, `corps_commander`,
    /// `field_marshal`, `navy_leader`, `ace`).
    pub kind: String,
    /// country_leader: ideology.
    pub ideology: Option<String>,
    /// advisor: slot / idea_token / ledger.
    pub slot: Option<String>,
    pub idea_token: Option<String>,
    pub ledger: Option<String>,
    /// Unit leaders (corps_commander/field_marshal/navy_leader):
    /// skill stats.
    pub skills: BTreeMap<String, i64>,
    /// Role traits (country_leader, unit leaders).
    pub traits: Vec<String>,
    /// Keys of unmodeled members (allowed/visible/available/
    /// ai_will_do/…) — honesty.
    pub other_keys: Vec<String>,
}

/// One character from the catalog.
#[derive(Clone, Debug, Default)]
pub struct Character {
    /// Character id (also the recruit key): `GER_adolf_hitler`.
    pub id: String,
    /// Localization key for the name.
    pub name: String,
    /// Owning country tag (from the file name, `GER.txt` → GER).
    pub tag: String,
    pub portraits: Portraits,
    pub roles: Vec<CharRole>,
}

fn parse_traits(doc: &Doc, idx: u32) -> Vec<String> {
    let mut out = Vec::new();
    for e in doc.members_ro(idx) {
        if e.key.is_none() {
            if let Some(s) = ro_text(doc, e.idx) {
                out.push(s);
            }
        }
    }
    out
}

fn parse_role(doc: &Doc, kind: &str, idx: u32) -> CharRole {
    let mut r = CharRole { kind: kind.to_string(), ..Default::default() };
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        if k.eq_ignore_ascii_case("ideology") {
            r.ideology = ro_text(doc, m.idx);
        } else if k.eq_ignore_ascii_case("slot") {
            r.slot = ro_text(doc, m.idx);
        } else if k.eq_ignore_ascii_case("idea_token") {
            r.idea_token = ro_text(doc, m.idx);
        } else if k.eq_ignore_ascii_case("ledger") {
            r.ledger = ro_text(doc, m.idx);
        } else if k.eq_ignore_ascii_case("traits") {
            if doc.is_container(m.idx) {
                r.traits = parse_traits(doc, m.idx);
            }
        } else if k.eq_ignore_ascii_case("skill")
            || k.eq_ignore_ascii_case("attack_skill")
            || k.eq_ignore_ascii_case("defense_skill")
            || k.eq_ignore_ascii_case("planning_skill")
            || k.eq_ignore_ascii_case("logistics_skill")
            || k.eq_ignore_ascii_case("coordination_skill")
            || k.eq_ignore_ascii_case("maneuvering_skill")
        {
            if let Some(x) = doc.val_int(m.idx) {
                r.skills.insert(k.to_ascii_lowercase(), x);
            }
        } else {
            r.other_keys.push(k.to_owned());
        }
    }
    r
}

fn parse_character(doc: &Doc, id: &str, tag: &str, idx: u32) -> Character {
    let mut c = Character { id: id.to_string(), tag: tag.to_string(), ..Default::default() };
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        if k.eq_ignore_ascii_case("name") {
            c.name = ro_text(doc, m.idx).unwrap_or_default();
        } else if k.eq_ignore_ascii_case("portraits") {
            if doc.is_container(m.idx) {
                for role in doc.members_ro(m.idx) {
                    let Some(role_name) = role.key else { continue };
                    if !doc.is_container(role.idx) {
                        continue;
                    }
                    let role_key = role_name.to_ascii_lowercase();
                    for size in doc.members_ro(role.idx) {
                        if let (Some(sz), Some(gfx)) = (size.key, ro_text(doc, size.idx)) {
                            c.portraits
                                .entry(role_key.clone())
                                .or_default()
                                .insert(sz.to_ascii_lowercase(), gfx);
                        }
                    }
                }
            }
        } else if (k.eq_ignore_ascii_case("country_leader")
            || k.eq_ignore_ascii_case("advisor")
            || k.eq_ignore_ascii_case("corps_commander")
            || k.eq_ignore_ascii_case("field_marshal")
            || k.eq_ignore_ascii_case("navy_leader")
            || k.eq_ignore_ascii_case("ace"))
            && doc.is_container(m.idx)
        {
            c.roles.push(parse_role(doc, &k.to_ascii_lowercase(), m.idx));
        }
    }
    c
}

/// Load the whole catalog: character id → Character, from every
/// `common/characters/<TAG>.txt`.
pub fn load_characters(dir: &Path) -> Result<BTreeMap<String, Character>, Error> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| Error(format!("{}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    let parsed = par_map_indexed(&files, |_i, file| -> Result<Vec<(String, Character)>, Error> {
        let tag = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let doc = text_doc(file)?;
        let mut chars = Vec::new();
        // the file wraps its characters: `characters = { … }`
        for wrapper in doc.members_ro(0) {
            if !wrapper.key.map(|k| k.eq_ignore_ascii_case("characters")).unwrap_or(false) {
                continue;
            }
            if !doc.is_container(wrapper.idx) {
                continue;
            }
            for m in doc.members_ro(wrapper.idx) {
                let Some(id) = m.key else { continue };
                if !doc.is_container(m.idx) {
                    continue;
                }
                // character ids are TAG_xxx; skip non-character keys
                if !id.contains('_') {
                    continue;
                }
                let ch = parse_character(&doc, id, &tag, m.idx);
                chars.push((id.to_owned(), ch));
            }
        }
        Ok(chars)
    })?;
    let mut out = BTreeMap::new();
    for batch in parsed {
        for (id, ch) in batch {
            out.insert(id, ch);
        }
    }
    Ok(out)
}
