//! Tactic weighting and selection.
//!
//! ## Evidence
//!
//! * Binary Ninja `view_3` decompilation of `sub_10010d720`
//!   (`combatland.cpp:0xd3e`, HOI4 Mach-O, hash `5911cc…dea1`).
//! * Shipped data: `common/combat_tactics.txt` and
//!   `common/defines/00_defines.lua` (NMilitary).
//!
//! The engine builds a weight for every *active* tactic whose trigger
//! passes, then draws one by weighted random:
//!
//! ```text
//! w = base_scope_weight
//!   × (1e5 + COUNTER_ADVANTAGE·advantage)/1e5   if tactic is the counter of the enemy's current tactic   [arg6/arg7]
//!   × (1e5 + COUNTRY_PREFERRED_TACTIC_WEIGHT_FACTOR + modifier)/1e5  if tactic == country preferred   [data_10342c918]
//!   × (1e5 + ARMY_GENERAL_PREFERRED_TACTIC_WEIGHT_FACTOR)/1e5       if tactic == army general preferred [data_10342c928]
//!   × (1e5 + FIELD_MARSHAL_PREFERRED_TACTIC_WEIGHT_FACTOR)/1e5      if tactic == field marshal preferred [data_10342c938]
//! chance = w / Σw
//! ```
//!
//! The three preferred factors are named by the tooltip keys emitted in
//! the same function (`TACTIC_WEIGHT_MODIFIER_PREFERRED_TACTIC`,
//! `…_ARMY_GENERAL_PREFERRED_TACTIC`, `…_FIELD_MARSHAL_PREFERRED_TACTIC`)
//! and match the three defines exactly. The counter factor
//! (`data_10342c958`) is not a named define slot in the shipped lua; it is
//! mapped to `INITIATIVE_PICK_COUNTER_ADVANTAGE_FACTOR` (the only
//! counter-related combat define) — that mapping is **UNVERIFIED**.
//!
//! `base_scope_weight` is `sub_10012e7a0(tactic, scope)`: the tactic's
//! `base = { factor = … modifier = { … } }` block evaluated against the
//! combat scope. [`TacticCatalog`] loads the static `factor` part from the
//! shipped file; conditional modifiers are trigger-gated and remain for
//! the full scope evaluator.

use crate::SCALE;

/// Weight factors applied by `sub_10010d720` (all 1e5 fixed point).
#[derive(Clone, Debug)]
pub struct TacticWeightFactors {
    /// `COUNTRY_PREFERRED_TACTIC_WEIGHT_FACTOR = 0.25`
    /// (`00_defines.lua`, `data_10342c918`).
    pub country_preferred: i64,
    /// `ARMY_GENERAL_PREFERRED_TACTIC_WEIGHT_FACTOR = 0.5`
    /// (`data_10342c928`).
    pub army_general_preferred: i64,
    /// `FIELD_MARSHAL_PREFERRED_TACTIC_WEIGHT_FACTOR = 0.25`
    /// (`data_10342c938`).
    pub field_marshal_preferred: i64,
    /// `INITIATIVE_PICK_COUNTER_ADVANTAGE_FACTOR = 0.35`
    /// (`data_10342c958`, mapping UNVERIFIED).
    pub counter_advantage: i64,
}

impl Default for TacticWeightFactors {
    fn default() -> Self {
        TacticWeightFactors {
            country_preferred: 25_000,
            army_general_preferred: 50_000,
            field_marshal_preferred: 25_000,
            counter_advantage: 35_000,
        }
    }
}

/// One tactic entry, loaded from `common/combat_tactics.txt` or supplied
/// by the caller.
#[derive(Clone, Debug, Default)]
pub struct Tactic {
    pub id: i64,
    /// The script key, e.g. `tactic_basic_attack`.
    pub key: String,
    pub is_attacker: bool,
    /// The static base weight (the `base` block's leading `factor`,
    /// in 1e5 fixed point; `factor = 4` → `4·SCALE`).
    pub base_weight: i64,
    /// `countered_by = <tactic>` (the tactic that counters this one).
    pub countered_by: Option<i64>,
    /// The phase this tactic belongs to (`phase = close_combat`), if any.
    pub phase: Option<String>,
    /// `attacker = 0.05` damage bonus (1e5 fixed point).
    pub attacker_bonus: i64,
    /// `defender = 0.05` damage bonus (1e5 fixed point).
    pub defender_bonus: i64,
}

/// A set of selectable tactics (the per-side slice of the catalog).
#[derive(Clone, Debug, Default)]
pub struct TacticDb {
    pub tactics: Vec<Tactic>,
}

impl TacticDb {
    pub fn by_id(&self, id: i64) -> Option<&Tactic> {
        self.tactics.iter().find(|t| t.id == id)
    }

    /// True when `counter` is the tactic that counters `tactic`
    /// (`countered_by`).
    pub fn is_countered_by(&self, tactic: i64, counter: i64) -> bool {
        self.by_id(tactic).and_then(|t| t.countered_by) == Some(counter)
    }
}

/// The weighting context (`sub_10010d720` inputs).
#[derive(Clone, Debug, Default)]
pub struct TacticContext {
    /// The country's preferred tactic (`data_10342c…` branch 1).
    pub country_preferred: Option<i64>,
    /// The army general's preferred tactic (branch 2).
    pub army_general_preferred: Option<i64>,
    /// The field marshal's preferred tactic (branch 3).
    pub field_marshal_preferred: Option<i64>,
    /// Extra country-preferred weight from the modifier stack
    /// (`CPdxModifier::GetValue` added to `data_10342c918`).
    pub country_preferred_modifier: i64,
    /// The tactic that counters the enemy's current tactic (`arg6`).
    pub counter_target: Option<i64>,
    /// Leader initiative advantage fed into the counter term (`arg7`).
    pub counter_advantage: i64,
    pub factors: TacticWeightFactors,
}

impl TacticContext {
    /// The weight of one tactic — the decompiled multiplier chain.
    pub fn weight(&self, db: &TacticDb, idx: usize) -> i64 {
        let t = &db.tactics[idx];
        let mut w = t.base_weight;
        if self.counter_target == Some(t.id) {
            w = w.saturating_mul(SCALE + self.factors.counter_advantage.saturating_mul(self.counter_advantage)) / SCALE;
        }
        if self.country_preferred == Some(t.id) {
            w = w.saturating_mul(SCALE + self.factors.country_preferred + self.country_preferred_modifier) / SCALE;
        }
        if self.army_general_preferred == Some(t.id) {
            w = w.saturating_mul(SCALE + self.factors.army_general_preferred) / SCALE;
        }
        if self.field_marshal_preferred == Some(t.id) {
            w = w.saturating_mul(SCALE + self.factors.field_marshal_preferred) / SCALE;
        }
        w.max(0)
    }

    /// The full weight table + the chance of each (`w/Σw`, 1e5 fixed).
    pub fn evaluate(&self, db: &TacticDb, allowed: &[bool]) -> (Vec<i64>, Vec<i64>) {
        let weights: Vec<i64> = (0..db.tactics.len())
            .map(|i| if allowed.get(i).copied().unwrap_or(true) { self.weight(db, i) } else { 0 })
            .collect();
        let total: i64 = weights.iter().sum();
        let chances: Vec<i64> = if total > 0 {
            weights.iter().map(|w| w.saturating_mul(SCALE) / total).collect()
        } else {
            vec![0; weights.len()]
        };
        (weights, chances)
    }
}

/// Numeric value of a parsed node (`Val::F32/F64/I32/…` or a numeric
/// bareword).
fn num(v: &cw_parser::Val) -> Option<f64> {
    use cw_parser::Val::*;
    match v {
        Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        I32(x) => Some(*x as f64),
        U32(x) => Some(*x as f64),
        I64(x) => Some(*x as f64),
        U64(x) => Some(*x as f64),
        F32(x) | F64(x) => Some(*x),
        Str(s) | Bare(s) => s.parse().ok(),
        Container(_) | Token(_) => None,
    }
}

fn text_of(v: &cw_parser::Val) -> Option<String> {
    match v {
        cw_parser::Val::Str(s) | cw_parser::Val::Bare(s) => Some(s.clone()),
        _ => None,
    }
}

/// The shipped `common/combat_tactics.txt` parsed into tactic entries.
#[derive(Clone, Debug, Default)]
pub struct TacticCatalog {
    pub tactics: Vec<Tactic>,
}

impl TacticCatalog {
    pub fn load(path: &std::path::Path) -> Result<TacticCatalog, String> {
        let data = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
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
        Ok(Self::from_doc(&doc))
    }

    fn from_doc(doc: &cw_parser::Doc) -> TacticCatalog {
        // pass 1: entries + key -> id
        let mut tactics: Vec<Tactic> = Vec::new();
        let mut names: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        let mut counter_names: Vec<(i64, String)> = Vec::new();
        for top in doc.members(0) {
            let Some(key) = &top.key else { continue };
            if !key.starts_with("tactic_") || !top.is_container() {
                continue;
            }
            let id = tactics.len() as i64;
            let mut t = Tactic { id, key: key.clone(), ..Default::default() };
            let mut active = true;
            let mut base_factor = 1.0f64;
            for m in doc.members(top.idx) {
                match m.key.as_deref() {
                    Some("is_attacker") => t.is_attacker = doc.val_bool(m.idx).unwrap_or(false),
                    Some("active") => active = doc.val_bool(m.idx).unwrap_or(true),
                    Some("phase") => t.phase = text_of(&m.val),
                    Some("attacker") => t.attacker_bonus = fp(num(&m.val).unwrap_or(0.0)),
                    Some("defender") => t.defender_bonus = fp(num(&m.val).unwrap_or(0.0)),
                    Some("countered_by") => {
                        if let Some(name) = text_of(&m.val) {
                            counter_names.push((id, name));
                        }
                    }
                    Some("base") => {
                        for b in doc.members(m.idx) {
                            match b.key.as_deref() {
                                Some("factor") => base_factor *= num(&b.val).unwrap_or(1.0),
                                Some("add") => base_factor += num(&b.val).unwrap_or(0.0),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            if active {
                t.base_weight = fp(base_factor);
                names.insert(t.key.clone(), id);
                tactics.push(t);
            }
        }
        // pass 2: resolve countered_by names
        for (id, name) in counter_names {
            if let Some(&cid) = names.get(&name) {
                if let Some(t) = tactics.iter_mut().find(|t| t.id == id) {
                    t.countered_by = Some(cid);
                }
            }
        }
        TacticCatalog { tactics }
    }

    /// The per-side selectable slice (trigger `is_attacker`).
    pub fn db_for(&self, attacker: bool) -> TacticDb {
        TacticDb {
            tactics: self.tactics.iter().filter(|t| t.is_attacker == attacker).cloned().collect(),
        }
    }
}

fn fp(v: f64) -> i64 {
    (v * SCALE as f64).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(weights: &[(i64, i64, Option<i64>)]) -> TacticDb {
        TacticDb {
            tactics: weights
                .iter()
                .map(|&(id, w, cb)| Tactic {
                    id,
                    key: format!("tactic_{id}"),
                    is_attacker: true,
                    base_weight: w,
                    countered_by: cb,
                    ..Default::default()
                })
                .collect(),
        }
    }

    #[test]
    fn weights_follow_the_decompiled_multiplier_chain() {
        // sub_10010d720: base × counter × country × army general × field marshal
        let d = db(&[(1, 4 * SCALE, None)]);
        let ctx = TacticContext {
            country_preferred: Some(1),
            army_general_preferred: Some(1),
            field_marshal_preferred: Some(1),
            counter_target: Some(1),
            counter_advantage: 1,
            ..Default::default()
        };
        let (w, _) = ctx.evaluate(&d, &[true]);
        // 4 × 1.35 × 1.25 × 1.5 × 1.25
        let expect = (4.0 * 1.35 * 1.25 * 1.5 * 1.25 * SCALE as f64).round() as i64;
        assert!((w[0] - expect).abs() <= 3, "got {}, expected {expect}", w[0]);
    }

    #[test]
    fn preferences_only_boost_their_own_tactic() {
        let d = db(&[(1, SCALE, None), (2, SCALE, None)]);
        let ctx = TacticContext { country_preferred: Some(1), ..Default::default() };
        let (w, _) = ctx.evaluate(&d, &[true, true]);
        assert_eq!(w[0], 125_000);
        assert_eq!(w[1], 100_000);
    }

    #[test]
    fn disallowed_tactics_get_zero_weight() {
        let d = db(&[(1, SCALE, None), (2, SCALE, None)]);
        let ctx = TacticContext::default();
        let (w, c) = ctx.evaluate(&d, &[true, false]);
        assert_eq!(w[1], 0);
        assert_eq!(c[1], 0);
    }

    fn parse_text(src: &str) -> TacticCatalog {
        let data = src.as_bytes().to_vec();
        let parsed = cw_parser::text::parse(&data, 0).unwrap();
        let doc = cw_parser::Doc {
            path: "<test>".into(),
            data,
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: cw_parser::Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        TacticCatalog::from_doc(&doc)
    }

    #[test]
    fn catalog_parses_weights_effects_and_counters() {
        let cat = parse_text(
            r#"
            tactic_a = { is_attacker = yes active = yes base = { factor = 4 } countered_by = tactic_b attacker = 0.05 }
            tactic_b = { is_attacker = no active = yes base = { factor = 2 modifier = { add = 4 has_trait = x } } defender = 0.25 }
            tactic_off = { is_attacker = yes active = no base = { factor = 9 } }
            "#,
        );
        assert_eq!(cat.tactics.len(), 2, "inactive tactic dropped");
        let a = cat.tactics.iter().find(|t| t.key == "tactic_a").unwrap();
        assert!(a.is_attacker);
        assert_eq!(a.base_weight, 4 * SCALE);
        assert_eq!(a.attacker_bonus, 5_000);
        let b = cat.tactics.iter().find(|t| t.key == "tactic_b").unwrap();
        assert!(!b.is_attacker);
        // the conditional `modifier` is trigger-gated and not folded in
        assert_eq!(b.base_weight, 2 * SCALE);
        assert_eq!(b.defender_bonus, 25_000);
        assert_eq!(a.countered_by, Some(b.id));
        assert_eq!(cat.db_for(true).tactics.len(), 1);
        assert_eq!(cat.db_for(false).tactics.len(), 1);
    }

    #[test]
    fn shipped_catalog_loads_when_game_data_is_present() {
        let Some(dir) = std::env::var_os("HOI4_DIR") else { return };
        let path = std::path::Path::new(&dir).join("common/combat_tactics.txt");
        if !path.exists() {
            return;
        }
        let cat = TacticCatalog::load(&path).expect("load combat_tactics");
        assert!(cat.tactics.len() >= 20, "expect the full tactic roster, got {}", cat.tactics.len());
        let basic = cat.tactics.iter().find(|t| t.key == "tactic_basic_attack").expect("basic attack");
        assert!(basic.is_attacker);
        assert_eq!(basic.base_weight, 4 * SCALE);
        let counter = cat.tactics.iter().find(|t| t.key == "tactic_counterattack").expect("counterattack");
        assert!(!counter.is_attacker);
        assert_eq!(counter.defender_bonus, 25_000);
        assert!(cat.tactics.iter().any(|t| t.countered_by.is_some()), "counters resolved");
    }
}
