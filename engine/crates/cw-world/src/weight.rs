//! Weight blocks — the shared `factor`/`add` + trigger-gated
//! modifier grammar used by THREE script surfaces:
//! * focus `ai_will_do = { factor = … modifier = {…} }`
//!   (session-41 decompile: CStrategicAI::UpdateFocusWeights
//!   consumes these per focus per day);
//! * event `mean_time_to_happen = { days = … modifier = {…} }`;
//! * event option `ai_chance = { base = … modifier = {…} }`.
//!
//! Shape (shipped data, all three surfaces):
//! ```text
//! mean_time_to_happen = {
//!     days = 180            # or months = 6, factor = 10, base = 75
//!     modifier = {          # ×N, each gated by its trigger members
//!         factor = 0        # or add = 2 — the weight delta
//!         CZE = { has_opinion = { target = GER value < 0 } }
//!     }
//! }
//! ```
//! The EVALUATION semantics (order of factor/add, multiplication
//! order) are pinned by the S7 decompile evidence; this module only
//! models the grammar (kept raw, evaluated against a TriggerCtx).

use cw_parser::model::{Doc, Val};

/// One `modifier = {…}` block: a weight delta gated by raw trigger
/// members.
#[derive(Clone, Debug, Default)]
pub struct WeightModifier {
    /// `factor = N` (multiply the running weight).
    pub factor: Option<f64>,
    /// `add = N` (add to the running weight).
    pub add: Option<f64>,
    /// The gating trigger members, RAW: (key, member index) — the
    /// evaluator (S7 trigger layer) decides pass/fail. `from`/scope
    /// keys are members like any other.
    pub triggers: Vec<(String, u32)>,
}

/// A parsed weight block.
#[derive(Clone, Debug, Default)]
pub struct WeightBlock {
    /// The base: `factor` / `base` (ai_will_do, ai_chance) or
    /// `days` / `months` (mean_time_to_happen — months = days × 30,
    /// the engine's fixed 30-day month, session-29 clock evidence).
    pub base: f64,
    /// The base was `days`/`months` (MTTH) rather than factor/base.
    pub mtth: bool,
    pub modifiers: Vec<WeightModifier>,
}

impl WeightBlock {
    /// Parse the weight block at container `idx`. `factor`-less
    /// blocks default base to 1.0 (engine default weight; `ai_chance`
    /// without base = 1).
    pub fn parse(doc: &Doc, idx: u32) -> WeightBlock {
        let mut w = WeightBlock { base: 1.0, ..Default::default() };
        let mut saw_base = false;
        for m in doc.members(idx) {
            let Some(k) = m.key.clone() else { continue };
            match k.as_str() {
                "factor" | "base" => {
                    w.base = as_f64(&m.val).unwrap_or(1.0);
                    saw_base = true;
                }
                "days" => {
                    w.base = as_f64(&m.val).unwrap_or(1.0);
                    w.mtth = true;
                    saw_base = true;
                }
                "months" => {
                    w.base = as_f64(&m.val).unwrap_or(1.0) * 30.0;
                    w.mtth = true;
                    saw_base = true;
                }
                "modifier" => {
                    if let Val::Container(_) = m.val {
                        w.modifiers.push(parse_modifier(doc, m.idx));
                    }
                }
                // unknown members (e.g. MTTH `factor` nested) ignored
                // with the raw kept via the block index the caller holds
                _ => {}
            }
        }
        let _ = saw_base;
        w
    }
}

fn parse_modifier(doc: &Doc, idx: u32) -> WeightModifier {
    let mut wm = WeightModifier::default();
    for m in doc.members(idx) {
        let Some(k) = m.key.clone() else { continue };
        match k.as_str() {
            "factor" => wm.factor = as_f64(&m.val),
            "add" => wm.add = as_f64(&m.val),
            // everything else is a gate trigger (kept raw)
            _ => wm.triggers.push((k, m.idx)),
        }
    }
    wm
}

fn as_f64(v: &Val) -> Option<f64> {
    match v {
        Val::F32(x) | Val::F64(x) => Some(*x),
        Val::I32(x) => Some(*x as f64),
        Val::U32(x) => Some(*x as f64),
        Val::I64(x) => Some(*x as f64),
        Val::U64(x) => Some(*x as f64),
        Val::Str(s) | Val::Bare(s) => s.parse().ok(),
        _ => None,
    }
}
