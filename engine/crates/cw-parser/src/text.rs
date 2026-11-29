//! Clausewitz *text* format: `HOI4txt` saves and ordinary mod/game text
//! files (`key=value`, containers `{ ... }`, quoted strings with `\"` escapes).
//!
//! The parser produces the same span-based arena as the binary parser, so the
//! same resolver, `show`/`find`/`export` code works for both. `set` splices
//! the new value token into the original bytes, leaving everything else
//! byte-identical.
//!
//! Grammar fidelity evidence (decompiled engine text lexer,
//! `analysis/decomp/parser/0x1029ac340__Lexer_TextTokenizer.md`):
//! * line comments start with `#`, `;` or `!` (token 9, skipped to `\n`)
//! * barewords terminate on whitespace, `= { } ( ) < > # ; ! , "`
//! * string escapes: only `\"` and `\\` are legal in the engine

use crate::model::*;
use std::borrow::Cow;
use std::collections::HashMap;

const fn make_byte_table(bytes: &[u8]) -> [bool; 256] {
    let mut table = [false; 256];
    let mut i = 0;
    while i < bytes.len() {
        table[bytes[i] as usize] = true;
        i += 1;
    }
    table
}

/// Characters that terminate a bareword token (engine lexer switch on
/// `c - 0x21`: chars absent from the accumulate list end the word).
const IS_WORD_BREAK: [bool; 256] = make_byte_table(b"={}()<>#!;,\"\t \r\n");
/// Whitespace AND commas (engine lexeme 8 = `,` — in the text grammar
/// it only ever acts as a list separator, e.g.
/// `names = { a, b, c }`; skipping it matches observed engine data).
const IS_SKIP: [bool; 256] = make_byte_table(b" \t\r\n,");

pub struct TextParseOut {
    pub nodes: Vec<Node>,
    pub strkeys: Vec<Box<str>>,
    pub end: usize,
}

struct TextParser<'a> {
    data: &'a [u8],
    nodes: Vec<Node>,
    strkeys: Vec<Box<str>>,
    strkey_ids: HashMap<Cow<'a, str>, u32>,
    o: usize,
}

/// Parse `data` starting at `start`.
pub fn parse(data: &[u8], start: usize) -> Result<TextParseOut, String> {
    // Engine tolerance: shipped PDX files sometimes carry a UTF-8 BOM
    // (e.g. history/countries/*); the engine's stream reads past it.
    let mut start = start;
    if data[start..].starts_with(b"\xEF\xBB\xBF") {
        start += 3;
    }
    let mut p = TextParser {
        data,
        nodes: Vec::with_capacity(data.len() / 8 + 16),
        strkeys: Vec::new(),
        strkey_ids: HashMap::new(),
        o: start,
    };
    p.nodes.push(Node {
        key: NONE,
        lex: OPEN,
        off: start as u32,
        len: (data.len() - start) as u32,
        kid0: NONE,
        nkids: 0,
        next: NONE,
                op: 0,
    });
    let (first, count) = p.parse_body(true)?;
    let end = p.o;
    let root = &mut p.nodes[0];
    root.kid0 = first;
    root.nkids = count;
    root.len = end.saturating_sub(start) as u32;
    Ok(TextParseOut {
        nodes: p.nodes,
        strkeys: p.strkeys,
        end,
    })
}

impl<'a> TextParser<'a> {
    #[inline]
    fn skip_ws(&mut self) {
        let data = self.data;
        let mut o = self.o;
        while o < data.len() && IS_SKIP[data[o] as usize] {
            o += 1;
        }
        self.o = o;
    }

    /// Skip whitespace and line comments. Engine evidence (text lexer
    /// `sub_1029ac340`, outer switch cases 0/2/0x1a): `!`, `#` and `;`
    /// each start a comment that runs to `\n`; the comment token (9)
    /// is never emitted, the lexer simply restarts after it.
    fn skip_ws_and_comments(&mut self) {
        let data = self.data;
        loop {
            self.skip_ws();
            if self.o < data.len()
                && matches!(data[self.o], b'#' | b';' | b'!')
            {
                let mut o = self.o + 1;
                while o < data.len() && data[o] != b'\n' {
                    o += 1;
                }
                self.o = o;
            } else {
                break;
            }
        }
    }

    #[inline]
    fn intern_borrowed(&mut self, s: &'a str) -> u32 {
        if let Some(&i) = self.strkey_ids.get(s) {
            return STRKEY | i;
        }
        let i = self.strkeys.len() as u32;
        self.strkey_ids.insert(Cow::Borrowed(s), i);
        self.strkeys.push(s.into());
        STRKEY | i
    }

    #[inline]
    fn intern_owned(&mut self, s: String) -> u32 {
        if let Some(&i) = self.strkey_ids.get(s.as_str()) {
            return STRKEY | i;
        }
        let i = self.strkeys.len() as u32;
        let b: Box<str> = s.as_str().into();
        self.strkey_ids.insert(Cow::Owned(s), i);
        self.strkeys.push(b);
        STRKEY | i
    }

    /// Fast-path key interning: unquoted / unescaped valid-UTF-8 keys look up
    /// directly via `&str` (zero allocation on cache hit, which is >99% of keys)
    /// and borrow into `strkey_ids` on cache miss. Falls back to `word_text`
    /// only for escaped quoted keys or non-UTF-8 bytes.
    #[inline]
    fn intern_word(&mut self, off: usize, len: usize, is_str: bool) -> u32 {
        let data = self.data;
        if !is_str {
            let raw = &data[off..off + len];
            if let Ok(s) = std::str::from_utf8(raw) {
                return self.intern_borrowed(s);
            }
            return self.intern_owned(String::from_utf8_lossy(raw).into_owned());
        }
        let inner = &data[off + 1..off + len - 1];
        if !inner.contains(&b'\\') {
            if let Ok(s) = std::str::from_utf8(inner) {
                return self.intern_borrowed(s);
            }
        }
        let ktext = self.word_text(off, len, true);
        self.intern_owned(ktext)
    }

    /// Read one bareword token at `self.o`. Returns (off, len, is_string).
    /// A bareword ends at whitespace, `=`, `{`, `}`, `"`.
    #[inline]
    fn read_word(&mut self) -> Result<(usize, usize, bool), String> {
        let data = self.data;
        let start = self.o;
        if start >= data.len() {
            return Err("unexpected EOF where a token was expected".into());
        }
        if data[start] == b'"' {
            let mut o = start + 1;
            while o < data.len() {
                match data[o] {
                    b'\\' if o + 1 < data.len() => o += 2,
                    b'"' => {
                        o += 1;
                        self.o = o;
                        return Ok((start, o - start, true));
                    }
                    _ => o += 1,
                }
            }
            self.o = o;
            return Err(format!("unterminated string at 0x{start:x}"));
        }
        let mut o = start;
        while o < data.len() && !IS_WORD_BREAK[data[o] as usize] {
            o += 1;
        }
        self.o = o;
        if o == start {
            return Err(format!(
                "unexpected character 0x{:02x} at 0x{:x}",
                data[start], start
            ));
        }
        Ok((start, o - start, false))
    }

    fn word_text(&self, off: usize, len: usize, is_str: bool) -> String {
        if is_str {
            let inner = &self.data[off + 1..off + len - 1];
            let mut out = Vec::with_capacity(inner.len());
            let mut i = 0;
            while i < inner.len() {
                if inner[i] == b'\\' && i + 1 < inner.len() {
                    out.push(inner[i + 1]);
                    i += 2;
                } else {
                    out.push(inner[i]);
                    i += 1;
                }
            }
            String::from_utf8_lossy(&out).into_owned()
        } else {
            String::from_utf8_lossy(&self.data[off..off + len]).into_owned()
        }
    }

    /// One level of a container body. Returns (first child, child count);
    /// children are linked via `Node::next`.
    fn parse_body(&mut self, _top: bool) -> Result<(u32, u32), String> {
        let mut first: u32 = NONE;
        let mut last: u32 = NONE;
        let mut count: u32 = 0;
        loop {
            self.skip_ws_and_comments();
            if self.o >= self.data.len() {
                // Engine evidence (CPdxModifier::ReadMember /
                // CReader::ReadContainer): EOF (lexer token 0x13)
                // breaks the member loop exactly like CLOSE —
                // unbalanced-but-shipped files (e.g.
                // common/ideas/SOV.txt, which is missing its final
                // '}') parse fine because EOF *is* the implicit
                // container close.
                break;
            }
            if self.data[self.o] == b'}' {
                self.o += 1;
                break; // also terminates a top-level body
            }
            // Bare container element (engine lexer: OPEN token in
            // element position): `colors = { { … } { … } }` — arrays
            // of anonymous containers.
            if self.data[self.o] == b'{' {
                let vi = self.parse_value()?;
                if first == NONE {
                    first = vi;
                } else {
                    self.nodes[last as usize].next = vi;
                }
                last = vi;
                count += 1;
                continue;
            }
            // read first token: key or bare value
            let (toff, tlen, is_str) = self.read_word()?;
            // Engine annotation protocol (GetToken, sub_1029b61d0 →
            // CReader::SkipAnnotation sub_1029b5560): members whose
            // key starts with '@' are consumed and discarded.
            if !is_str && self.data[toff] == b'@' {
                self.skip_ws_and_comments();
                if self.o < self.data.len() && self.data[self.o] == b'=' {
                    self.o += 1;
                    self.discard_value()?;
                }
                count += 1; // consumed, not emitted (engine parity)
                continue;
            }
            self.skip_ws_and_comments();
            let is_op = self.o < self.data.len()
                && matches!(self.data[self.o], b'=' | b'>' | b'<');
            let vi = if is_op {
                // Engine evidence (CReader::GetToken, sub_1029b61d0):
                // after a member key the reader accepts operators
                // EQUAL(1), '>'(0x1d3) and '<'(0x1d4) — the
                // `key > { … }` collection syntax — and reads the
                // value identically. (`?=` = 0x318 is NOT accepted
                // by GetToken; leave unhandled.)
                let op = match self.data[self.o] {
                    b'>' => GREATER_THAN,
                    b'<' => LESS_THAN,
                    _ => EQUAL,
                };
                self.o += 1;
                let vi = self.parse_value()?;
                let k = self.intern_word(toff, tlen, is_str);
                self.nodes[vi as usize].key = k;
                self.nodes[vi as usize].op = op;
                vi
            } else {
                // bare array element
                let lex = if is_str { T_STR } else { T_BARE };
                self.nodes.push(Node {
                    key: NONE,
                    lex,
                    off: toff as u32,
                    len: tlen as u32,
                    kid0: NONE,
                    nkids: 0,
                    next: NONE,
                op: 0,
                });
                (self.nodes.len() - 1) as u32
            };
            if first == NONE {
                first = vi;
            } else {
                self.nodes[last as usize].next = vi;
            }
            last = vi;
            count += 1;
        }
        if last != NONE {
            self.nodes[last as usize].next = NONE;
        }
        Ok((first, count))
    }

    /// Consume a value without building nodes (used for `@`-annotation
    /// discards). Mirrors the engine's token-level skip.
    fn discard_value(&mut self) -> Result<(), String> {
        self.skip_ws_and_comments();
        if self.o >= self.data.len() {
            return Err("unexpected EOF after '@' annotation".into());
        }
        if self.data[self.o] == b'{' {
            self.o += 1;
            loop {
                self.skip_ws_and_comments();
                if self.o >= self.data.len() {
                    return Err("unterminated '@' annotation block".into());
                }
                if self.data[self.o] == b'}' {
                    self.o += 1;
                    return Ok(());
                }
                self.discard_value()?;
            }
        }
        let (_, _, _) = self.read_word()?;
        Ok(())
    }

    fn parse_value(&mut self) -> Result<u32, String> {
        self.skip_ws_and_comments();
        if self.o >= self.data.len() {
            return Err("unexpected EOF where a value was expected".into());
        }
        let start = self.o;
        match self.data[self.o] {
            b'{' => {
                self.o += 1;
                let idx = self.nodes.len() as u32;
                self.nodes.push(Node {
                    key: NONE,
                    lex: OPEN,
                    off: start as u32,
                    len: 0,
                    kid0: NONE,
                    nkids: 0,
                    next: NONE,
                op: 0,
                });
                let (first, count) = self.parse_body(false)?;
                let end = self.o as u32; // just past '}'
                let nd = &mut self.nodes[idx as usize];
                nd.kid0 = first;
                nd.nkids = count;
                nd.len = end - start as u32;
                Ok(idx)
            }
            b'}' => Err(format!("unexpected '}}' at 0x{start:x}")),
            _ => {
                let (off, len, is_str) = self.read_word()?;
                // Keyword-tagged container: `color = rgb { 153 0 51 }`
                // — the engine's value readers accept a token keyword
                // (`rgb`, `hsv`, …) followed by an inline block with
                // no operator. The container is kept as the value;
                // the keyword is dropped (documented arena-model
                // deviation).
                if !is_str {
                    self.skip_ws_and_comments();
                    if self.o < self.data.len() && self.data[self.o] == b'{' {
                        return self.parse_value();
                    }
                }
                let lex = if is_str { T_STR } else { T_BARE };
                self.nodes.push(Node {
                    key: NONE,
                    lex,
                    off: off as u32,
                    len: len as u32,
                    kid0: NONE,
                    nkids: 0,
                    next: NONE,
                op: 0,
                });
                Ok((self.nodes.len() - 1) as u32)
            }
        }
    }
}

/// Encode a replacement text value token for `set`.
pub fn encode_value(lex: u16, input: &str) -> Result<Vec<u8>, String> {
    match lex {
        OPEN | CLOSE => Err("cannot assign to a container".into()),
        T_BARE => {
            let t = input.trim();
            if t.is_empty() {
                return Err("empty value".into());
            }
            if t.bytes().any(|c| {
                c.is_ascii_whitespace() || c == b'=' || c == b'{' || c == b'}' || c == b'"'
            }) {
                return Err(format!(
                    "bareword values cannot contain whitespace, '=', '{{', '}}' or '\"': {t:?}"
                ));
            }
            Ok(t.as_bytes().to_vec())
        }
        _ => {
            // T_STR (and any other lexeme defaults to a quoted string)
            let mut s = input.trim();
            if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
                s = &s[1..s.len() - 1];
            }
            let mut out = Vec::with_capacity(s.len() + 2);
            out.push(b'"');
            for c in s.bytes() {
                if c == b'"' || c == b'\\' {
                    out.push(b'\\');
                }
                out.push(c);
            }
            out.push(b'"');
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_tables_match_original_sets() {
        let orig_skip = b" \t\r\n,";
        let orig_break = b"={}()<>#!;,\"\t \r\n";
        for b in 0u8..=255 {
            assert_eq!(IS_SKIP[b as usize], orig_skip.contains(&b), "IS_SKIP mismatch at {b:#x}");
            assert_eq!(
                IS_WORD_BREAK[b as usize],
                orig_break.contains(&b),
                "IS_WORD_BREAK mismatch at {b:#x}"
            );
        }
    }

    #[test]
    fn intern_fast_path_and_escaped_keys() {
        let input = br#"
            # comment
            foo = 1
            foo = 2
            "foo" = 3
            "bar\"baz" = 4
            "bar\"baz" = 5
            arr = { a, b, c }
        "#;
        let out = parse(input, 0).expect("parse");
        // "foo" and bare `foo` must intern to the exact same key index
        assert_eq!(out.strkeys.len(), 3);
        assert_eq!(&*out.strkeys[0], "foo");
        assert_eq!(&*out.strkeys[1], "bar\"baz");
        assert_eq!(&*out.strkeys[2], "arr");

        let mut keys = Vec::new();
        let mut cur = out.nodes[0].kid0;
        while cur != NONE {
            let n = out.nodes[cur as usize];
            keys.push(&*out.strkeys[(n.key & !STRKEY) as usize]);
            cur = n.next;
        }
        assert_eq!(keys, vec!["foo", "foo", "foo", "bar\"baz", "bar\"baz", "arr"]);
    }

    #[test]
    fn intern_non_utf8_key_fallback() {
        let input = b"\xFFkey = 1\n\xFFkey = 2\n";
        let out = parse(input, 0).expect("parse");
        assert_eq!(out.strkeys.len(), 1);
        assert_eq!(&*out.strkeys[0], "\u{FFFD}key");
    }
}
