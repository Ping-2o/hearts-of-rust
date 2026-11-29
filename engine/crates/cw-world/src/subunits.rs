//! The subunit database (`common/units/*.txt`) and the template
//! cross-validation the engine enforces.
//!
//! Shape: `sub_units = { <key> = { … type = { infantry support … } … } }`.
//! A subunit is SUPPORT-type iff its `type` array contains `support`
//! (binary-confirmed: CDivisionTemplateData::ReadMember checks the
//! subunit's cached flag at +0x4ab bit0 — "Subunit is of support
//! type" / "Subunit is not of support type" errors; session-22
//! decompile, analysis/decomp/units/).

use crate::{par_map_indexed, ro_text, text_doc, Error};
use std::collections::BTreeMap;
use std::path::Path;

/// One subunit definition.
#[derive(Clone, Debug, Default)]
pub struct SubUnit {
    pub name: String,
    /// `type = {…}` categories (`infantry`, `support`, `flame`, …).
    pub types: Vec<String>,
    /// `manpower = N` (per-regiment manpower — infantry = 1000).
    pub manpower: Option<i64>,
    /// `equipment = { <equipment> = <amount per unit> }` (the
    /// production driver's need surface; e.g. infantry: 100
    /// infantry_equipment_0).
    pub equipment: BTreeMap<String, i64>,
}

impl SubUnit {
    /// The engine's support flag (+0x4ab bit0).
    pub fn is_support(&self) -> bool {
        self.types.iter().any(|t| t == "support")
    }
}

/// Load every subunit from `common/units/*.txt`, keyed by unit name.
pub fn load_subunits(dir: &Path) -> Result<BTreeMap<String, SubUnit>, Error> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| Error(format!("{}: {e}", dir.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    let parsed = par_map_indexed(&files, |_i, file| -> Result<Vec<(String, SubUnit)>, Error> {
        let doc = text_doc(file)?;
        let mut units = Vec::new();
        for wrapper in doc.members_ro(0) {
            if !wrapper.key.map(|k| k.eq_ignore_ascii_case("sub_units")).unwrap_or(false) {
                continue;
            }
            if !doc.is_container(wrapper.idx) {
                continue;
            }
            for m in doc.members_ro(wrapper.idx) {
                let Some(name) = m.key else { continue };
                if !doc.is_container(m.idx) {
                    continue;
                }
                let mut u = SubUnit { name: name.to_owned(), ..Default::default() };
                for f in doc.members_ro(m.idx) {
                    let Some(k) = f.key else { continue };
                    if k.eq_ignore_ascii_case("type") {
                        if doc.is_container(f.idx) {
                            for e in doc.members_ro(f.idx) {
                                if e.key.is_none() {
                                    if let Some(s) = ro_text(&doc, e.idx) {
                                        u.types.push(s);
                                    }
                                }
                            }
                        }
                    } else if k.eq_ignore_ascii_case("manpower") {
                        u.manpower = doc.val_int(f.idx);
                    } else if k.eq_ignore_ascii_case("need") && doc.is_container(f.idx) {
                        // need = { infantry_equipment = 100 … } (the
                        // production driver's need surface — the
                        // keys are EQUIPMENT ARCHETYPES)
                        for e in doc.members_ro(f.idx) {
                            if let (Some(eq), Some(n)) = (e.key, doc.val_int(e.idx)) {
                                u.equipment.insert(eq.to_owned(), n);
                            }
                        }
                    }
                }
                units.push((name.to_owned(), u));
            }
        }
        Ok(units)
    })?;
    let mut out = BTreeMap::new();
    for batch in parsed {
        for (name, u) in batch {
            out.insert(name, u);
        }
    }
    Ok(out)
}
