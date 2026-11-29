//! cw-script — the script-language surface (S7, PLAN.md §5).
//!
//! * the keyword registry: script effect/trigger keywords with their
//!   LexerToken ids (527 effects + 556 triggers)
//! * the scope-member surface: localization variable keywords
//!   (`[Country.GetName]`) with their per-scope member indices
//! * the event-scope links: `Player`/`This`/`Root`/`From`/`Prev`
//!
//! Data files are embedded from `data/`.

use std::collections::BTreeMap;

/// The two keyword families, each with its own registry singleton and
/// register function in the engine (sub_100f5ea50 / sub_1016614b0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeywordKind {
    Effect,
    Trigger,
}

/// One registered script keyword.
#[derive(Clone, Debug)]
pub struct Keyword {
    /// Engine LexerToken id (matches cw-tokens' lexeme table).
    pub token: u16,
    /// Script keyword name (`add_political_power`).
    pub name: String,
    /// The engine's `![MD]` documentation, if captured.
    pub doc: Option<String>,
}

/// The full keyword registry (effects + triggers).
#[derive(Clone)]
pub struct Registry {
    effects: BTreeMap<u16, Keyword>,
    triggers: BTreeMap<u16, Keyword>,
}

/// One scope's localization-variable member.
#[derive(Clone, Debug)]
pub struct ScopeMember {
    /// The engine-assigned member index (the loc resolver's enum).
    pub index: u32,
    /// The keyword usable as `[Scope.Name]`.
    pub name: String,
}

/// The event-scope link keywords (CEventScope pointer chain).
/// Evidence: mod_init_func_2756 — Player→0, This→1, Root→2, From→3,
/// Prev→4, then scope types.
pub const SCOPE_LINK_PLAYER: u32 = 0;
pub const SCOPE_LINK_THIS: u32 = 1;
pub const SCOPE_LINK_ROOT: u32 = 2;
pub const SCOPE_LINK_FROM: u32 = 3;
pub const SCOPE_LINK_PREV: u32 = 4;

const EFFECT_REGISTRY: &str = include_str!("../data/effects.txt");
const TRIGGER_REGISTRY: &str = include_str!("../data/triggers.txt");
const SCOPE_REGISTRATIONS: &str = include_str!("../data/scopes.txt");

fn parse_registry(text: &str) -> BTreeMap<u16, Keyword> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split('\t');
        let (Some(tok), Some(name)) = (
            parts.next().and_then(|t| u16::from_str_radix(t.trim_start_matches("0x"), 16).ok()),
            parts.next(),
        ) else {
            continue;
        };
        if name == "?" || tok == 0 {
            continue;
        }
        let doc = parts
            .nth(1)
            .filter(|d| !d.is_empty())
            .map(|d| d.replace("\\n", "\n"));
        out.insert(tok, Keyword { token: tok, name: name.into(), doc });
    }
    out
}

impl Registry {
    /// Parse the embedded extraction files.
    pub fn load() -> Registry {
        Registry {
            effects: parse_registry(EFFECT_REGISTRY),
            triggers: parse_registry(TRIGGER_REGISTRY),
        }
    }

    pub fn effects(&self) -> impl Iterator<Item = &Keyword> {
        self.effects.values()
    }

    pub fn triggers(&self) -> impl Iterator<Item = &Keyword> {
        self.triggers.values()
    }

    pub fn keyword(&self, kind: KeywordKind, token: u16) -> Option<&Keyword> {
        match kind {
            KeywordKind::Effect => self.effects.get(&token),
            KeywordKind::Trigger => self.triggers.get(&token),
        }
    }

    pub fn by_name(&self, kind: KeywordKind, name: &str) -> Option<&Keyword> {
        match kind {
            KeywordKind::Effect => self.effects.values().find(|k| k.name == name),
            KeywordKind::Trigger => self.triggers.values().find(|k| k.name == name),
        }
    }

    pub fn len(&self, kind: KeywordKind) -> usize {
        match kind {
            KeywordKind::Effect => self.effects.len(),
            KeywordKind::Trigger => self.triggers.len(),
        }
    }
}

/// A scope's member surface (e.g. `Country.GetName`).
pub struct Scope {
    pub name: String,
    pub members: Vec<ScopeMember>,
}

/// All scopes parsed from the embedded scope member table.
/// Primary use: keyword-index lookup.
pub fn scopes() -> Vec<Scope> {
    let mut out = Vec::new();
    let mut cur: Option<Scope> = None;
    for line in SCOPE_REGISTRATIONS.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(name) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some(s) = cur.take() {
                out.push(s);
            }
            cur = Some(Scope { name: name.to_string(), members: Vec::new() });
        } else if let Some((idx, name)) = trimmed.split_once('\t') {
            if let Ok(index) = idx.parse() {
                if !name.is_empty() {
                    if let Some(s) = cur.as_mut() {
                        s.members.push(ScopeMember { index, name: name.into() });
                    }
                }
            }
        }
    }
    if let Some(s) = cur.take() {
        out.push(s);
    }
    out
}

/// Member index of a `[Scope.Name]` localization variable, searched
/// across all extracted scopes (evidence-true for the common scopes).
pub fn loc_member_index(scope: &str, member: &str) -> Option<(String, u32)> {
    for s in scopes() {
        if s.name.eq_ignore_ascii_case(scope) {
            if let Some(m) = s.members.iter().find(|m| m.name == member) {
                return Some((s.name.clone(), m.index));
            }
        }
    }
    None
}
