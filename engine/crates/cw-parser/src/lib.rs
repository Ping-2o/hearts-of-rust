//! cw-parser — Clausewitz script parsing, S1 of the engine port
//! (PLAN.md §5).
//!
//! Ports the *observed* behavior of the engine's `CReader`/`CToken`
//! layer: the binary (jomini-lexeme) grammar of HOI4 saves and career
//! profiles, and the text (Clausewitz `.txt`) grammar, both with
//! byte-perfect round-trip guarantees.
//!
//! Evidence: the grammar quirks (string-key members; F32's 8-byte sign-extended
//! payload) were discovered and verified empirically against five
//! 39–70 MB ironman saves — see README.md and the integration tests.
//! Symbol-level decompilation evidence (`analysis/decomp/`) refines
//! this once Ghidra analysis completes; the API is expected to stay
//! stable because it is behavior-verified, not symbol-verified.

pub mod binary;
pub mod model;
pub mod reader;
pub mod text;

pub use model::{Doc, Format, Node, Val};
