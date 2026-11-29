//! Token table for the Clausewitz *binary* format: lexeme id -> name.
//!
//! When `data/hoi4_tokens.txt` is present locally at build time it is
//! embedded automatically (`EMBEDDED_TOKENS`). On a clean checkout without
//! extracted token data, `EMBEDDED_TOKENS` is empty and a token file can be
//! supplied at runtime via `HOI4_TOKENS` or the CLI `--tokens <file>`.

use std::collections::HashMap;

mod tokens_data {
    include!(concat!(env!("OUT_DIR"), "/tokens_data.rs"));
}

/// The bundled token table, embedded at compile time when present locally.
pub const EMBEDDED_TOKENS: &str = tokens_data::RAW_TOKENS;

#[derive(Default)]
pub struct Tokens {
    /// id -> name (sparse)
    names: Vec<Option<Box<str>>>,
    /// name -> id (first wins)
    ids: HashMap<Box<str>, u16>,
}

impl Tokens {
    pub fn parse(text: &str) -> Tokens {
        let mut names: Vec<Option<Box<str>>> = vec![None; 65536];
        let mut ids: HashMap<Box<str>, u16> = HashMap::new();
        let mut n = 0usize;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut it = line.splitn(2, char::is_whitespace);
            let Some(hex) = it.next() else { continue };
            let Some(rest) = it.next() else { continue };
            let name = rest.trim();
            if name.is_empty() {
                continue;
            }
            let Ok(id) = u16::from_str_radix(hex.trim_start_matches("0x"), 16) else {
                continue;
            };
            let b: Box<str> = name.into();
            if ids.get(b.as_ref()).is_none() {
                ids.insert(b.clone(), id);
            }
            names[id as usize] = Some(b);
            n += 1;
        }
        let _ = n;
        Tokens { names, ids }
    }

    pub fn embedded() -> Tokens {
        if !EMBEDDED_TOKENS.is_empty() {
            return Tokens::parse(EMBEDDED_TOKENS);
        }
        if let Ok(path) = std::env::var("HOI4_TOKENS") {
            if let Ok(text) = std::fs::read_to_string(&path) {
                return Tokens::parse(&text);
            }
        }
        Tokens::parse("")
    }

    pub fn get(&self, id: u16) -> Option<&str> {
        self.names[id as usize].as_deref()
    }

    /// Name if known, else `0x####` placeholder (Python `tokname` parity).
    pub fn name_or_hex(&self, id: u16) -> String {
        match self.get(id) {
            Some(s) => s.to_string(),
            None => format!("0x{id:04x}"),
        }
    }

    pub fn id_of(&self, name: &str) -> Option<u16> {
        self.ids.get(name).copied()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_synthetic_tokens() {
        let t = Tokens::parse("# comment\n0x000b id\n0x2d49 countries\n");
        assert_eq!(t.len(), 2);
        assert_eq!(t.get(0x000b), Some("id"));
        assert_eq!(t.id_of("countries"), Some(0x2d49));
        assert_eq!(t.name_or_hex(0x000b), "id");
        assert_eq!(t.name_or_hex(0x1234), "0x1234");
    }

    #[test]
    fn embedded_loads_cleanly() {
        let t = Tokens::embedded();
        if !EMBEDDED_TOKENS.is_empty() {
            assert!(t.len() > 10_000, "expected >10k tokens, got {}", t.len());
            assert_eq!(t.get(0x445d), Some("rangers"));
        } else {
            assert_eq!(t.name_or_hex(0x445d), "0x445d");
        }
    }
}
