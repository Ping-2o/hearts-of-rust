//! Order of battle (`history/units/*.txt`) — the 1936/1939 unit
//! start state. Static extraction of the three file families the
//! game ships (verified against all 603 real files):
//!
//! * **land**: top-level `division_template = {…}` blocks (name,
//!   division_names_group, role, `regiments`/`support` slots with
//!   `x`/`y`) plus one `units = { division = {…} … }` block
//!   (division_name = ordered counter or literal name, location,
//!   division_template ref, start_experience_factor).
//! * **air**: one `air_wings = { <province id> = { <equipment> = {
//!   owner amount version_name }, name } … }` block per file.
//! * **naval**: `units = { fleet = { name, naval_base, task_force = {
//!   name, location, ship = {…} } } }`.
//!
//! Differential facts (see tests/world.rs): every division's
//! template ref resolves inside its own file; division locations
//! are land (one engine quirk: a single lake placement) and air-wing
//! locations land or sea; the engine tolerates `set_oob` refs to
//! files that do not exist (39 in the base game — releasable
//! countries with no shipped OOB).

use crate::{par_map_indexed, ro_text, text_doc, Error};
use std::collections::BTreeMap;
use std::path::Path;

/// One regiment/support slot: `infantry = { x = 0 y = 1 }`.
#[derive(Clone, Debug)]
pub struct Slot {
    pub unit_type: String,
    pub x: i64,
    pub y: i64,
}

/// A `division_template = {…}` block.
#[derive(Clone, Debug, Default)]
pub struct DivisionTemplate {
    pub name: String,
    /// `division_names_group` (unit-naming group key).
    pub names_group: Option<String>,
    /// `role = motorized` (optional template role).
    pub role: Option<String>,
    pub regiments: Vec<Slot>,
    pub support: Vec<Slot>,
}

/// One placed division inside `units = {…}`.
#[derive(Clone, Debug, Default)]
pub struct Division {
    /// Literal `division_name = "…"`, if not ordered.
    pub name: Option<String>,
    /// `name_order` when `is_name_ordered = yes`.
    pub name_order: Option<i64>,
    /// `division_template = "…"` — the template to instantiate.
    pub template: String,
    /// Province id the division starts in.
    pub location: Option<i64>,
    /// `start_experience_factor`.
    pub experience: Option<f64>,
}

/// One equipment line inside an air wing: `small_plane_airframe_0 =
/// { owner = "GER" amount = 40 version_name = "He 51" }`.
#[derive(Clone, Debug, Default)]
pub struct AirEquipment {
    pub equipment: String,
    pub owner: Option<String>,
    pub amount: i64,
    pub version_name: Option<String>,
}

/// One air wing: keyed by its starting province id.
#[derive(Clone, Debug, Default)]
pub struct AirWing {
    pub location: i64,
    pub name: Option<String>,
    pub equipment: Vec<AirEquipment>,
}

/// One ship inside a task force.
#[derive(Clone, Debug, Default)]
pub struct Ship {
    pub name: Option<String>,
    /// Hull `definition` (heavy_cruiser, destroyer, …).
    pub definition: Option<String>,
    pub experience: Option<f64>,
    /// (equipment type, amount) from the equipment container.
    pub equipment: Vec<(String, i64)>,
}

/// A named task force at one location.
#[derive(Clone, Debug, Default)]
pub struct TaskForce {
    pub name: Option<String>,
    pub location: Option<i64>,
    pub ships: Vec<Ship>,
}

/// A fleet (one naval base).
#[derive(Clone, Debug, Default)]
pub struct Fleet {
    pub name: Option<String>,
    pub naval_base: Option<i64>,
    pub task_forces: Vec<TaskForce>,
}

/// One loaded `history/units/<name>.txt` file (any mix of the three
/// families — the game's files contain exactly one family each).
#[derive(Clone, Debug, Default)]
pub struct Oob {
    /// File stem (`GER_1936_nsb`).
    pub name: String,
    pub templates: Vec<DivisionTemplate>,
    pub divisions: Vec<Division>,
    pub air_wings: Vec<AirWing>,
    pub fleets: Vec<Fleet>,
}

impl Oob {
    /// Do all `division.template` refs resolve to a template declared
    /// in this same file? NOTE: the engine's resolution scope is the
    /// UNION of all OOBs loaded for the country (`set_oob` history +
    /// the `load_oob` effect, registry token 0x3471 — e.g. the AST
    /// "Rats of Tobruk" divisions live in one file, their template in
    /// another, both loaded by the same focus chain). Use
    /// [`crate::World::unresolved_template_refs`] for the faithful
    /// union-level check.
    pub fn templates_resolve(&self) -> bool {
        let names: std::collections::BTreeSet<&str> =
            self.templates.iter().map(|t| t.name.as_str()).collect();
        self.divisions.iter().all(|d| names.contains(d.template.as_str()))
    }
}

fn parse_slots(doc: &crate::Doc, idx: u32) -> Vec<Slot> {
    let mut out = Vec::new();
    for m in doc.members_ro(idx) {
        let Some(unit_type) = m.key else { continue };
        if !doc.is_container(m.idx) {
            continue;
        }
        let mut slot = Slot { unit_type: unit_type.to_owned(), x: 0, y: 0 };
        for f in doc.members_ro(m.idx) {
            match f.key {
                Some("x") => slot.x = doc.val_int(f.idx).unwrap_or(0),
                Some("y") => slot.y = doc.val_int(f.idx).unwrap_or(0),
                _ => {}
            }
        }
        out.push(slot);
    }
    out
}

fn parse_template(doc: &crate::Doc, idx: u32) -> DivisionTemplate {
    let mut t = DivisionTemplate::default();
    for m in doc.members_ro(idx) {
        match m.key {
            Some("name") => t.name = ro_text(doc, m.idx).unwrap_or_default(),
            Some("division_names_group") => t.names_group = ro_text(doc, m.idx),
            Some("role") => t.role = ro_text(doc, m.idx),
            Some("regiments") => t.regiments = parse_slots(doc, m.idx),
            Some("support") => t.support = parse_slots(doc, m.idx),
            _ => {}
        }
    }
    t
}

fn parse_division(doc: &crate::Doc, idx: u32) -> Division {
    let mut d = Division::default();
    for m in doc.members_ro(idx) {
        match m.key {
            Some("division_name") => {
                if doc.is_container(m.idx) {
                    for f in doc.members_ro(m.idx) {
                        match f.key {
                            Some("name") => d.name = ro_text(doc, f.idx),
                            Some("name_order") => d.name_order = doc.val_int(f.idx),
                            _ => {}
                        }
                    }
                } else {
                    d.name = ro_text(doc, m.idx);
                }
            }
            Some("division_template") => d.template = ro_text(doc, m.idx).unwrap_or_default(),
            Some("location") => d.location = doc.val_int(m.idx),
            Some("start_experience_factor") => d.experience = doc.val_num(m.idx),
            _ => {}
        }
    }
    d
}

fn parse_air_wing(doc: &crate::Doc, key: &str, idx: u32) -> AirWing {
    let mut w = AirWing { location: key.parse().unwrap_or(0), ..Default::default() };
    for m in doc.members_ro(idx) {
        match m.key {
            Some("name") => w.name = ro_text(doc, m.idx),
            Some(k) if doc.is_container(m.idx) => {
                // equipment-typed members: any other container
                let mut e = AirEquipment { equipment: k.to_owned(), ..Default::default() };
                for f in doc.members_ro(m.idx) {
                    match f.key {
                        Some("owner") => e.owner = ro_text(doc, f.idx),
                        Some("amount") => e.amount = doc.val_int(f.idx).unwrap_or(0),
                        Some("version_name") => e.version_name = ro_text(doc, f.idx),
                        _ => {}
                    }
                }
                w.equipment.push(e);
            }
            _ => {}
        }
    }
    w
}

fn parse_ship(doc: &crate::Doc, idx: u32) -> Ship {
    let mut s = Ship::default();
    for m in doc.members_ro(idx) {
        match m.key {
            Some("name") => s.name = ro_text(doc, m.idx),
            Some("definition") => s.definition = ro_text(doc, m.idx),
            Some("start_experience_factor") => s.experience = doc.val_num(m.idx),
            Some("equipment") if doc.is_container(m.idx) => {
                for e in doc.members_ro(m.idx) {
                    let Some(eq_name) = e.key else { continue };
                    if !doc.is_container(e.idx) {
                        continue;
                    }
                    let mut amount = 0i64;
                    for f in doc.members_ro(e.idx) {
                        if f.key == Some("amount") {
                            amount = doc.val_int(f.idx).unwrap_or(0);
                        }
                    }
                    s.equipment.push((eq_name.to_owned(), amount));
                }
            }
            _ => {}
        }
    }
    s
}

fn parse_task_force(doc: &crate::Doc, idx: u32) -> TaskForce {
    let mut tf = TaskForce::default();
    for m in doc.members_ro(idx) {
        match m.key {
            Some("name") => tf.name = ro_text(doc, m.idx),
            Some("location") => tf.location = doc.val_int(m.idx),
            Some("ship") if doc.is_container(m.idx) => {
                tf.ships.push(parse_ship(doc, m.idx));
            }
            _ => {}
        }
    }
    tf
}

fn parse_fleet(doc: &crate::Doc, idx: u32) -> Fleet {
    let mut f = Fleet::default();
    for m in doc.members_ro(idx) {
        match m.key {
            Some("name") => f.name = ro_text(doc, m.idx),
            Some("naval_base") => f.naval_base = doc.val_int(m.idx),
            Some("task_force") if doc.is_container(m.idx) => {
                f.task_forces.push(parse_task_force(doc, m.idx));
            }
            _ => {}
        }
    }
    f
}

/// Load every `history/units/*.txt` file, keyed by file stem.
pub fn load_oobs(units_dir: &Path) -> Result<BTreeMap<String, Oob>, Error> {
    let mut files: Vec<_> = std::fs::read_dir(units_dir)
        .map_err(|e| Error(format!("{}: {e}", units_dir.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "txt").unwrap_or(false))
        .collect();
    files.sort();
    let parsed = par_map_indexed(&files, |_i, file| -> Result<(String, Oob), Error> {
        let stem = file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let doc = text_doc(file)?;
        let mut oob = Oob { name: stem.clone(), ..Default::default() };
        for m in doc.members_ro(0) {
            let Some(key) = m.key else { continue };
            if !doc.is_container(m.idx) {
                continue;
            }
            match key {
                "division_template" => {
                    oob.templates.push(parse_template(&doc, m.idx));
                }
                "units" => {
                    for u in doc.members_ro(m.idx) {
                        if !doc.is_container(u.idx) {
                            continue;
                        }
                        match u.key {
                            Some("division") => oob.divisions.push(parse_division(&doc, u.idx)),
                            Some("fleet") => oob.fleets.push(parse_fleet(&doc, u.idx)),
                            _ => {}
                        }
                    }
                }
                "air_wings" => {
                    for w in doc.members_ro(m.idx) {
                        if let Some(k) = w.key {
                            if doc.is_container(w.idx) {
                                oob.air_wings.push(parse_air_wing(&doc, k, w.idx));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok((stem, oob))
    })?;
    let mut out = BTreeMap::new();
    for (stem, oob) in parsed {
        out.insert(stem, oob);
    }
    Ok(out)
}
