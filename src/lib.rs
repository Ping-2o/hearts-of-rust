//! hoi4tools — CLI/GUI editor for HOI4 saves and career profiles.
//!
//! The parser core lives in the engine workspace crates and is
//! re-exported here unchanged (no forks — see AGENTS.md conventions):
//! * `cw-tokens`  — lexeme token table  (engine/crates/cw-tokens)
//! * `cw-parser`  — binary & text parser (engine/crates/cw-parser)

pub use cw_parser::{binary, model, reader, text};
pub use cw_tokens as tokens;

pub mod main_helpers;
pub mod path;
pub mod render;
