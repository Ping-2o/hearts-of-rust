//! Engine-faithful reader API (S1 port completion).
//!
//! Mirrors `CReader::GetToken`'s key/operator/value protocol
//! (sub_1029b61d0) over the parsed arena: iterate a container's
//! members as `(key, operator, value)` triples exactly the way the
//! engine's database/ReadMember loops consume them.
//!
//! Engine facts baked in (all decompiled, see
//! analysis/decomp/parser/):
//! * operators: EQUAL (0x0001), GREATER_THAN (0x01D3 `>`),
//!   LESS_THAN (0x01D4 `<`)
//! * bare array elements have no key and no operator
//! * `@`-annotation members are already discarded by the text parser
//! * binary members always carry EQUAL

use crate::model::{Doc, EQUAL, GREATER_THAN, LESS_THAN, Val};

/// The member operator, engine lexeme ids preserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Equal,
    GreaterThan,
    LessThan,
    Unknown(u16),
}

impl Op {
    pub fn from_lexeme(l: u16) -> Op {
        match l {
            EQUAL => Op::Equal,
            GREATER_THAN => Op::GreaterThan,
            LESS_THAN => Op::LessThan,
            other => Op::Unknown(other),
        }
    }

    /// Engine lexeme id (0 for bare elements).
    pub fn lexeme(&self) -> u16 {
        match self {
            Op::Equal => EQUAL,
            Op::GreaterThan => GREATER_THAN,
            Op::LessThan => LESS_THAN,
            Op::Unknown(l) => *l,
        }
    }
}

impl std::fmt::Display for Op {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Op::Equal => write!(f, "="),
            Op::GreaterThan => write!(f, ">"),
            Op::LessThan => write!(f, "<"),
            Op::Unknown(l) => write!(f, "op(0x{l:04x})"),
        }
    }
}

/// One `key <op> value` member, as the engine's readers see it.
#[derive(Clone, Debug)]
pub struct Member {
    /// Resolved key name (None for bare array elements).
    pub key: Option<String>,
    /// Operator that introduced the member (engine lexeme semantics).
    pub op: Op,
    /// Arena index of the value node.
    pub idx: u32,
    /// Decoded value.
    pub val: Val,
}

impl Member {
    pub fn is_container(&self) -> bool {
        matches!(self.val, Val::Container(_))
    }
}

/// Iterator over the members of a container — the `GetToken` view.
pub struct Members<'a> {
    doc: &'a Doc,
    cur: u32,
    /// false: iterate keyed members; true: bare array elements.
    elements: bool,
}

impl Doc {
    /// Keyed members of container `i` in document order (bare array
    /// elements skipped — see [`Doc::elements`]).
    pub fn members(&self, i: u32) -> Members<'_> {
        Members { doc: self, cur: self.nodes[i as usize].kid0, elements: false }
    }

    /// Bare array elements of container `i` in document order.
    pub fn elements(&self, i: u32) -> Members<'_> {
        Members { doc: self, cur: self.nodes[i as usize].kid0, elements: true }
    }
}

impl Iterator for Members<'_> {
    type Item = Member;

    fn next(&mut self) -> Option<Member> {
        loop {
            if self.cur == crate::model::NONE {
                return None;
            }
            let idx = self.cur as usize;
            let node = self.doc.nodes[idx];
            self.cur = node.next;
            let is_bare = node.key == crate::model::NONE;
            if is_bare != self.elements {
                continue;
            }
            let key = if is_bare {
                None
            } else {
                self.doc.key_name(&node)
            };
            let op = Op::from_lexeme(node.op);
            let val = self.doc.decode(idx as u32);
            return Some(Member { key, op, idx: idx as u32, val });
        }
    }
}
