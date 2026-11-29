//! Clausewitz *binary* format: parser, byte-perfect serializer and the typed
//! value encoder used by `set`.
//!
//! Grammar (extended and re-verified against real `.pr` files and 40-70 MB
//! ironman saves):
//!
//! ```text
//! body   := item* CLOSE?                     (top level ends at EOF)
//! item   := token_key EQUAL value            (object member, token key)
//!         | string EQUAL value               (object member, STRING key*)
//!         | value                            (bare array element)
//! value  := OPEN body CLOSE                  (container)
//!         | SCALAR                           (I32/U32/I64/U64/F32/F64/BOOL)
//!         | QUOTED | UNQUOTED                (u16 len + bytes)
//!         | token_u16                        (bare ID token, no payload)
//! ```
//!
//! (*) String keys are real: HOI4 saves contain members like `"GER" = {...}`
//! and `"0" = {...}` (history queue entries, keyed by number-strings). The
//! critical case is a length-1 string key: `[QUOTED][0x0001][ch][EQUAL]` —
//! the length prefix `0x0001` is identical to EQUAL, so the parser MUST read
//! the whole string token first and only then check for the trailing EQUAL.

use crate::model::*;
use cw_tokens::Tokens;

pub struct BinaryParseOut {
    pub nodes: Vec<Node>,
    /// Binary string-key arena: (lexeme, raw bytes).
    pub binkeys: Vec<(u16, Vec<u8>)>,
    pub end: usize,
}

struct BinParser<'a> {
    data: &'a [u8],
    nodes: Vec<Node>,
    binkeys: Vec<(u16, Vec<u8>)>,
    o: usize,
}

/// Parse `data` starting at `start`. Node index 0 is the synthetic root.
pub fn parse(data: &[u8], start: usize) -> Result<BinaryParseOut, String> {
    let mut p = BinParser {
        data,
        nodes: Vec::with_capacity(data.len() / 6 + 16),
        binkeys: Vec::new(),
        o: start,
    };
    // synthetic root at index 0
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
    let (first, count) = body(&mut p, true)?;
    let end = p.o;
    let root = &mut p.nodes[0];
    root.kid0 = first;
    root.nkids = count;
    root.len = (end - start) as u32;
    Ok(BinaryParseOut {
        nodes: p.nodes,
        binkeys: p.binkeys,
        end,
    })
}

/// One level of a container body. Returns (first child index, child count).
/// Children are linked via `Node::next`; the last sibling gets `next = NONE`.
fn body(p: &mut BinParser, top: bool) -> Result<(u32, u32), String> {
    let mut first_child: u32 = NONE;
    let mut last: u32 = NONE;
    let mut count: u32 = 0;
    loop {
        if p.o + 2 > p.data.len() {
            if top {
                break;
            }
            return Err(format!(
                "unexpected EOF inside container at 0x{:x}",
                p.o
            ));
        }
        let lead = rd16(p.data, p.o);
        if lead == CLOSE {
            p.o += 2;
            break; // CLOSE also terminates a top-level body
        }

        let vi: u32 = if lead == QUOTED || lead == UNQUOTED {
            // A string token: read it fully, then check for `=` (string key).
            let soff = p.o;
            if soff + 4 > p.data.len() {
                return Err(format!("truncated string at 0x{:x}", soff));
            }
            let sl = rd16(p.data, soff + 2) as usize;
            if soff + 4 + sl > p.data.len() {
                return Err(format!(
                    "string at 0x{:x} runs past end of file (len {})",
                    soff, sl
                ));
            }
            let slex = lead;
            let sbytes: Vec<u8> = p.data[soff + 4..soff + 4 + sl].to_vec();
            p.o += 4 + sl;
            if p.o + 2 <= p.data.len() && rd16(p.data, p.o) == EQUAL {
                p.o += 2;
                let v = parse_value(p)?;
                let idx = p.binkeys.len() as u32;
                p.binkeys.push((slex, sbytes));
                p.nodes[v as usize].key = BINKEY | idx;
                p.nodes[v as usize].op = EQUAL;
                v
            } else {
                // bare array element (a string)
                p.nodes.push(Node {
                    key: NONE,
                    lex: slex,
                    off: soff as u32,
                    len: (4 + sl) as u32,
                    kid0: NONE,
                    nkids: 0,
                    next: NONE,
                op: 0,
                });
                (p.nodes.len() - 1) as u32
            }
        } else {
            // token-key member or bare value
            if p.o + 4 > p.data.len() {
                return Err(format!("truncated item at 0x{:x}", p.o));
            }
            let nxt = rd16(p.data, p.o + 2);
            if nxt == EQUAL {
                let key = lead;
                p.o += 4;
                let v = parse_value(p)?;
                p.nodes[v as usize].key = key as u32;
                p.nodes[v as usize].op = EQUAL;
                v
            } else {
                // bare array element: the first u16 was the value's lexeme
                parse_value(p)?
            }
        };

        if first_child == NONE {
            first_child = vi;
        } else {
            p.nodes[last as usize].next = vi;
        }
        last = vi;
        count += 1;
    }
    if last != NONE {
        p.nodes[last as usize].next = NONE;
    }
    Ok((first_child, count))
}

fn parse_value(p: &mut BinParser) -> Result<u32, String> {
    let off = p.o;
    if off + 2 > p.data.len() {
        return Err(format!("truncated value at 0x{:x}", off));
    }
    let lex = rd16(p.data, off);
    match lex {
        CLOSE => Err(format!("unexpected CLOSE at 0x{:x}", off)),
        OPEN => {
            p.o = off + 2;
            let idx = p.nodes.len() as u32;
            // placeholder: kid0/nkids filled in after the body is parsed
            p.nodes.push(Node {
                key: NONE,
                lex: OPEN,
                off: off as u32,
                len: 0,
                kid0: NONE,
                nkids: 0,
                next: NONE,
                op: 0,
            });
            let (first, count) = body(p, false)?;
            let end = p.o as u32;
            let nd = &mut p.nodes[idx as usize];
            nd.kid0 = first;
            nd.nkids = count;
            nd.len = end - off as u32;
            Ok(idx)
        }
        QUOTED | UNQUOTED => {
            if off + 4 > p.data.len() {
                return Err(format!("truncated string at 0x{:x}", off));
            }
            let l = rd16(p.data, off + 2) as usize;
            p.o = off + 4 + l;
            if p.o > p.data.len() {
                return Err(format!(
                    "string at 0x{:x} runs past end of file (len {})",
                    off, l
                ));
            }
            Ok(p.push(lex, off))
        }
        _ if scalar_size(lex).is_some() => {
            let sz = scalar_size(lex).unwrap();
            p.o = off + 2 + sz;
            if p.o > p.data.len() {
                return Err(format!("scalar at 0x{:x} runs past end of file", off));
            }
            Ok(p.push(lex, off))
        }
        // bare ID token used as a value (no payload)
        _ => {
            p.o = off + 2;
            Ok(p.push(lex, off))
        }
    }
}

impl<'a> BinParser<'a> {
    fn push(&mut self, lex: u16, off: usize) -> u32 {
        self.nodes.push(Node {
            key: NONE,
            lex,
            off: off as u32,
            len: (self.o - off) as u32,
            kid0: NONE,
            nkids: 0,
            next: NONE,
                op: 0,
        });
        (self.nodes.len() - 1) as u32
    }
}

/// Re-encode the tree from the grammar. Byte-perfect for any file this parser
/// fully consumed; used by `verify` to prove the parse is exact.
pub fn serialize(doc: &Doc) -> Vec<u8> {
    let mut out = Vec::with_capacity(doc.data.len() + 16);
    out.extend_from_slice(&doc.data[..doc.start]);
    ser_body(doc, doc.kids(0), &mut out);
    out
}

// ---------------------------------------------------------------------------
// Builder — the write side (construct save/binary documents programmatically)
// ---------------------------------------------------------------------------

/// Programmatic builder for HOI4 binary saves. Produces the same
/// node arena + payload buffer the parser would have built, so
/// [`serialize`] re-encodes it into the on-disk grammar:
///
/// ```text
/// "HOI4bin" + member stream (token keys / QUOTED string keys, EQUAL ops)
/// ```
///
/// Key resolution mirrors the engine's writer (empirical, real saves:
/// 478,253 string keys vs 0 structural strings — structural member
/// names are token-table ids; dynamic names (tags, flags, focus ids,
/// variable names) are QUOTED (0x000F) string keys):
/// * a key present in the (static) token table → `[token id u16]`;
/// * anything else → `[0x000F][len u16][bytes]` string key.
pub struct Builder {
    tokens: Tokens,
    data: Vec<u8>,
    nodes: Vec<Node>,
    binkeys: Vec<(u16, Vec<u8>)>,
    /// stack of OPEN container indices (node 0 = synthetic root).
    stack: Vec<u32>,
    /// last child index per open container (sibling linking).
    last: Vec<u32>,
    /// child count per open container.
    count: Vec<u32>,
}

impl Builder {
    /// New save document. `tokens` should be the embedded static
    /// table (`Tokens::embedded()`), matching the engine's own
    /// name→id resolution.
    pub fn new(tokens: Tokens) -> Builder {
        let root = Node {
            key: NONE,
            lex: OPEN,
            off: 7,
            len: 0,
            kid0: NONE,
            nkids: 0,
            next: NONE,
            op: 0,
        };
        Builder {
            tokens,
            data: b"HOI4bin".to_vec(),
            nodes: vec![root],
            binkeys: Vec::new(),
            stack: vec![0],
            last: vec![NONE],
            count: vec![0],
        }
    }

    fn key_id(&mut self, key: Option<&str>) -> u32 {
        match key {
            None => NONE,
            Some(k) => match self.tokens.id_of(k) {
                Some(id) => id as u32,
                None => {
                    // QUOTED string key (the engine's dynamic-name form)
                    let idx = self.binkeys.len() as u32;
                    self.binkeys.push((QUOTED, k.as_bytes().to_vec()));
                    BINKEY | idx
                }
            },
        }
    }

    /// Link a freshly-pushed node into the current container.
    fn link(&mut self, idx: u32) {
        let top = self.stack.len() - 1;
        let last = self.last[top];
        if last == NONE {
            self.nodes[self.stack[top] as usize].kid0 = idx;
        } else {
            self.nodes[last as usize].next = idx;
        }
        self.last[top] = idx;
        self.count[top] += 1;
    }

    fn push(&mut self, key: Option<&str>, lex: u16, payload: &[u8]) -> u32 {
        let key_id = self.key_id(key);
        let off = self.data.len() as u32;
        self.data.extend_from_slice(&lex.to_le_bytes());
        self.data.extend_from_slice(payload);
        let idx = self.nodes.len() as u32;
        self.nodes.push(Node {
            key: key_id,
            lex,
            off,
            len: (2 + payload.len()) as u32,
            kid0: NONE,
            nkids: 0,
            next: NONE,
            op: if key.is_some() { EQUAL } else { 0 },
        });
        self.link(idx);
        idx
    }

    /// Open a container member. The matching [`close`] terminates it.
    pub fn open(&mut self, key: Option<&str>) -> u32 {
        let key_id = self.key_id(key);
        let off = self.data.len() as u32;
        self.data.extend_from_slice(&OPEN.to_le_bytes());
        let idx = self.nodes.len() as u32;
        self.nodes.push(Node {
            key: key_id,
            lex: OPEN,
            off,
            len: 0,
            kid0: NONE,
            nkids: 0,
            next: NONE,
            op: if key.is_some() { EQUAL } else { 0 },
        });
        self.link(idx);
        self.stack.push(idx);
        self.last.push(NONE);
        self.count.push(0);
        idx
    }

    /// Close the innermost open container.
    pub fn close(&mut self) -> u32 {
        let idx = self.stack.pop().expect("unbalanced close()");
        self.last.pop();
        let n = self.count.pop().unwrap();
        let end = self.data.len() as u32;
        self.data.extend_from_slice(&CLOSE.to_le_bytes());
        let nd = &mut self.nodes[idx as usize];
        nd.nkids = n;
        nd.len = end - nd.off; // spans children + CLOSE (parser parity)
        idx
    }

    /// CFixedPoint scalar (`F32` = i64 × 100,000 — session-32 model).
    pub fn f32(&mut self, key: Option<&str>, v: f64) {
        let x = (v * 100_000.0).round() as i64;
        self.push(key, F32, &x.to_le_bytes());
    }

    pub fn i32(&mut self, key: Option<&str>, v: i32) {
        self.push(key, I32, &v.to_le_bytes());
    }

    pub fn u32(&mut self, key: Option<&str>, v: u32) {
        self.push(key, U32, &v.to_le_bytes());
    }

    pub fn i64(&mut self, key: Option<&str>, v: i64) {
        self.push(key, I64, &v.to_le_bytes());
    }

    pub fn f64(&mut self, key: Option<&str>, v: f64) {
        let raw = (v * 32768.0).round() as i64;
        self.push(key, F64, &raw.to_le_bytes());
    }

    pub fn bool(&mut self, key: Option<&str>, v: bool) {
        self.push(key, BOOL, &[v as u8]);
    }

    /// QUOTED string value (the engine's dominant string form:
    /// ids, names, loc keys — 389,052 of 478,253 string keys/values
    /// in the reference save).
    pub fn str(&mut self, key: Option<&str>, v: &str) {
        let b = v.as_bytes();
        let mut p = Vec::with_capacity(b.len() + 2);
        p.extend_from_slice(&(b.len() as u16).to_le_bytes());
        p.extend_from_slice(b);
        self.push(key, QUOTED, &p);
    }

    /// UNQUOTED string value (the engine's secondary form, e.g.
    /// token-ish barewords: 89,201 uses in the reference save).
    pub fn bare(&mut self, key: Option<&str>, v: &str) {
        let b = v.as_bytes();
        let mut p = Vec::with_capacity(b.len() + 2);
        p.extend_from_slice(&(b.len() as u16).to_le_bytes());
        p.extend_from_slice(b);
        self.push(key, UNQUOTED, &p);
    }

    /// RGB color value (`rgb { r g b }` lexeme, 0x0243).
    pub fn rgb(&mut self, key: Option<&str>, r: u8, g: u8, b: u8) {
        self.push(key, RGB, &[r, g, b]);
    }

    /// Bare token value by name (e.g. `yes`-like token ids that are
    /// neither strings nor scalars).
    pub fn token(&mut self, key: Option<&str>, name: &str) {
        let id = self
            .tokens
            .id_of(name)
            .unwrap_or_else(|| panic!("unknown token value: {name:?}"));
        self.push(key, id, &[]);
    }

    /// Finish: assemble the [`Doc`] (root child links + CLOSE
    /// accounting identical to `parse`) and return it.
    pub fn finish(mut self) -> Doc {
        while self.stack.len() > 1 {
            self.close();
        }
        let end = self.data.len() as u32;
        let first = self.nodes[0].kid0;
        let n = self.count[0];
        self.nodes[0].nkids = n;
        self.nodes[0].len = end - 7;
        let _ = first;
        Doc {
            path: String::new(),
            data: self.data,
            nodes: self.nodes,
            strkeys: Vec::new(),
            binkeys: self.binkeys,
            fmt: Format::SaveBinary,
            start: 7,
            tokens: self.tokens,
        }
    }

    /// Finish and encode to the on-disk save bytes (`HOI4bin` + body).
    pub fn to_bytes(self) -> Vec<u8> {
        serialize(&self.finish())
    }
}

fn ser_body(doc: &Doc, kids: Kids, out: &mut Vec<u8>) {
    for i in kids {
        let n = doc.nodes[i];
        if n.key != NONE {
            if n.key & BINKEY != 0 {
                let (lex, raw) = &doc.binkeys[(n.key & !BINKEY) as usize];
                out.extend_from_slice(&lex.to_le_bytes());
                out.extend_from_slice(&(raw.len() as u16).to_le_bytes());
                out.extend_from_slice(raw);
            } else {
                out.extend_from_slice(&(n.key as u16).to_le_bytes());
            }
            out.extend_from_slice(&EQUAL.to_le_bytes());
        }
        out.extend_from_slice(&n.lex.to_le_bytes());
        if n.lex == OPEN {
            ser_body(doc, doc.kids(i as u32), out);
            out.extend_from_slice(&CLOSE.to_le_bytes());
        } else if n.lex == QUOTED || n.lex == UNQUOTED {
            let s = (n.off + 4) as usize;
            let e = (n.off + n.len) as usize;
            let payload = &doc.data[s..e];
            out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
            out.extend_from_slice(payload);
        } else if scalar_size(n.lex).is_some() {
            let s = (n.off + 2) as usize;
            let e = (n.off + n.len) as usize;
            out.extend_from_slice(&doc.data[s..e]);
        }
        // bare token: lexeme id only, no payload
    }
}

/// Encode a new value token (for `set`): strings and bare ID-token values.
/// Scalars are handled by [`encode_scalar_payload`] (payload-level splices).
pub fn encode_value(tokens: &Tokens, lex: u16, input: &str) -> Result<Vec<u8>, String> {
    let t = input.trim();
    let mut out = Vec::with_capacity(t.len() + 16);
    match lex {
        QUOTED | UNQUOTED => {
            let mut s = t;
            if s.len() >= 2
                && (s.starts_with('"') || s.starts_with('\''))
                && s.ends_with(s.as_bytes()[0] as char)
            {
                s = &s[1..s.len() - 1];
            }
            let b = s.as_bytes();
            if b.len() > u16::MAX as usize {
                return Err(format!("string too long ({} bytes)", b.len()));
            }
            out.extend_from_slice(&lex.to_le_bytes());
            out.extend_from_slice(&(b.len() as u16).to_le_bytes());
            out.extend_from_slice(b);
        }
        // bare ID token value: accept a token name or 0x-hex id
        _ if crate::model::scalar_size(lex).is_none() => {
            let id = match tokens.id_of(t) {
                Some(id) => id,
                None => {
                    let h = t.strip_prefix("0x").unwrap_or(t);
                    u16::from_str_radix(h, 16)
                        .map_err(|_| format!("unknown token name: {t:?}"))?
                }
            };
            out.extend_from_slice(&id.to_le_bytes());
        }
        _ => {
            return Err(format!(
                "scalar lexeme 0x{lex:04x}: use encode_scalar_payload"
            ))
        }
    }
    Ok(out)
}

/// Encode the replacement *payload* for a fixed-width scalar (excluding the
/// lexeme id; for F32 this is the full 8-byte i64 = value × 65,536,000,
/// sign-extended — see the F32 const docs in model.rs).
pub fn encode_scalar_payload(lex: u16, input: &str) -> Result<Vec<u8>, String> {
    let t = input.trim();
    match lex {
        BOOL => {
            let v = matches!(t.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
            Ok(vec![v as u8])
        }
        F32 => {
            let v: f64 = t.parse().map_err(|_| format!("not a number: {t:?}"))?;
            // CFixedPoint: i64 = value × 100,000 (plain i64 range — the
            // engine writes the CFixedPoint's raw i64).
            let x = (v * 100_000.0).round();
            if x < i64::MIN as f64 || x > i64::MAX as f64 {
                return Err(format!("value {v} out of F32 range"));
            }
            Ok((x as i64).to_le_bytes().to_vec())
        }
        F64 => {
            let v: f64 = t.parse().map_err(|_| format!("not a number: {t:?}"))?;
            let raw = (v * 32768.0).round() as i64;
            Ok(raw.to_le_bytes().to_vec())
        }
        I32 => {
            let v: i32 = t.parse().map_err(|_| format!("not a valid integer: {t:?}"))?;
            Ok(v.to_le_bytes().to_vec())
        }
        U32 => {
            let v: u32 = t.parse().map_err(|_| format!("not a valid integer: {t:?}"))?;
            Ok(v.to_le_bytes().to_vec())
        }
        I64 => {
            let v: i64 = t.parse().map_err(|_| format!("not a valid integer: {t:?}"))?;
            Ok(v.to_le_bytes().to_vec())
        }
        U64 => {
            let v: u64 = t.parse().map_err(|_| format!("not a valid integer: {t:?}"))?;
            Ok(v.to_le_bytes().to_vec())
        }
        _ => Err(format!("not a scalar lexeme: 0x{lex:04x}")),
    }
}
