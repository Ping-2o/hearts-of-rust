//! Core data model: the node arena, format detection and value decoding.
//!
//! The whole document is one flat `Vec<Node>` arena. Every node stores the
//! byte *span* of its value token in the original buffer, so parsing is
//! zero-copy and the serializer can reproduce the input byte-for-byte.
//!
//! One node == one item == `key` (member key) + value. Bare array elements
//! have `key == NO_KEY`. Children of a container are contiguous in the arena
//! (`kid0 .. kid0+nkids`).

use cw_tokens::Tokens;

// ---------------------------------------------------------------------------
// jomini lexeme ids (verified against .pr files and HOI4bin saves)
// ---------------------------------------------------------------------------
pub const EQUAL: u16 = 0x0001;
// Engine-faithful operator tokens (CReader::GetToken, sub_1029b61d0,
// accepts all three; names verified against the token table):
pub const GREATER_THAN: u16 = 0x01D3; // ">" — "greater_than" (key > { … } lists)
pub const LESS_THAN: u16 = 0x01D4; // "<" — "less_than"
pub const EXISTS_EQ: u16 = 0x0318; // "?=" — emitted by the text lexer; NOT accepted by GetToken
pub const OPEN: u16 = 0x0003;
pub const CLOSE: u16 = 0x0004;
pub const I32: u16 = 0x000C;
// save format: an **8-byte** i64 payload = the CFixedPoint value × 100,000
// (scale 1e5, 5 decimals — engine-verified twice over: session 3 decompiled
// CFixedPoint::ToString at scale 1e5; session 32 confirmed the save members:
// stability 80,000→0.80, war_support 65,000→0.65 [GER 1939 oracle],
// USA representatives_total 43,500,000→435, DEN core-state array
// 10,100,000→101 — see F32_PAYLOAD_RESOLUTION.md). Values observed on disk
// fit ±2^47, so the high u16 is 0x0000/0xFFFF in practice (pure sign bits of
// the i64, NOT a separate field). CBinLexer::advance (sub_1029ad190, case
// token==0xD) reads exactly these 8 bytes and formats the i64 in decimal.
pub const F32: u16 = 0x000D;
pub const BOOL: u16 = 0x000E;
pub const QUOTED: u16 = 0x000F;
pub const U32: u16 = 0x0014;
pub const UNQUOTED: u16 = 0x0017;
// save format: raw i64 / 32768 — evidence: resource stockpiles
// (fuel/other/consumed) are exact multiples of 32768 in real saves,
// see analysis/decomp/core/0x1029fd0f0__CFixedPoint_ToString.md;
// the engine's binary-script dialect treats 0x167 as a plain i64,
// the save reader applies the /32768.
pub const F64: u16 = 0x0167;
pub const RGB: u16 = 0x0243;
pub const U64: u16 = 0x029C;
pub const I64: u16 = 0x0317;

// pseudo-lexemes for the *text* format (never appear in binary files)
pub const T_STR: u16 = 0xFF01; // quoted string (span includes the quotes)
pub const T_BARE: u16 = 0xFF02; // bareword / number / date

pub fn lex_name(l: u16) -> &'static str {
    match l {
        EQUAL => "EQUAL",
        OPEN => "OPEN",
        CLOSE => "CLOSE",
        I32 => "I32",
        F32 => "F32",
        BOOL => "BOOL",
        QUOTED => "QUOTED",
        U32 => "U32",
        UNQUOTED => "UNQUOTED",
        F64 => "F64",
        RGB => "RGB",
        U64 => "U64",
        I64 => "I64",
        T_STR => "STR",
        T_BARE => "BARE",
        _ => "TOKEN",
    }
}

/// Payload size of fixed-width scalar lexemes.
///
/// NOTE: lexeme 0x000D ("F32") carries an **8-byte** payload in HOI4 binary
/// data (ENGINE-VERIFIED — CBinLexer::advance reads 8 bytes for token 0xD,
/// sub_1029ad190 case 1): a plain i64 = the CFixedPoint value × 100,000
/// (scale 1e5). Earlier sessions parsed this as a 6-byte payload + a spurious
/// trailing bare token — both framings tile the file identically, which is
/// why byte-perfect round-trips never discriminated; the raw-byte census and
/// the stability/war_support/representatives_total oracles (session 32)
/// settled both the WIDTH (8) and the SCALE (1e5).
/// Verified on ironman saves (40-70 MB): with the 8-byte payload every file
/// parses to a perfectly balanced EOF and no phantom bare 0x0000/0xFFFF
/// elements remain after F32 members.
pub fn scalar_size(l: u16) -> Option<usize> {
    match l {
        I32 | U32 => Some(4),
        F32 => Some(8),
        I64 | U64 | F64 => Some(8),
        BOOL => Some(1),
        _ => None,
    }
}

/// Decoded payload of a scalar (the *value* part). For F32 the full 8-byte
/// i64 IS the value (48-bit fixed point, sign-extended) — edits replace the
/// whole payload.
pub fn scalar_value_size(l: u16) -> Option<usize> {
    scalar_size(l)
}

// ---------------------------------------------------------------------------
// Arena
// ---------------------------------------------------------------------------
pub const NONE: u32 = u32::MAX; // "no key" / "no children" sentinel
pub const STRKEY: u32 = 0x8000_0000; // bit flag: key is an index into `strkeys` (text)
pub const BINKEY: u32 = 0x4000_0000; // bit flag: key is an index into `binkeys` (binary string key)

/// One borrowed member (the evaluator's hot path — no allocation).
#[derive(Clone, Copy, Debug)]
pub struct RoMember<'a> {
    pub key: Option<&'a str>,
    /// The value node's arena index.
    pub idx: u32,
    /// The member's operator.
    pub op: u16,
}

/// Borrowed member iterator — follows sibling links; yields
/// `RoMember` (key borrowed, no Val decode).
pub struct RoMembers<'a> {
    doc: &'a Doc,
    cur: u32,
}

impl<'a> Iterator for RoMembers<'a> {
    type Item = RoMember<'a>;

    fn next(&mut self) -> Option<RoMember<'a>> {
        if self.cur == NONE {
            return None;
        }
        let idx = self.cur as usize;
        let node = self.doc.nodes[idx];
        self.cur = node.next;
        let key = self.doc.key_str(&node);
        Some(RoMember { key, idx: idx as u32, op: node.op })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Node {
    /// Member key: token id (binary), `STRKEY|idx` (text), or `NONE` for bare
    /// array elements.
    pub key: u32,
    /// Value lexeme id.
    pub lex: u16,
    /// Byte offset of the value token (start of the lexeme u16 / text token).
    pub off: u32,
    /// Total length of the value token in bytes (including the lexeme id).
    pub len: u32,
    /// Arena index of the first child (`NONE` for leaves).
    pub kid0: u32,
    /// Number of children.
    pub nkids: u32,
    /// Arena index of the next sibling (`NONE` for the last child of a body).
    /// Children form a singly linked list: `kid0`, `node[kid0].next`, ...
    /// This is required because DFS arena order interleaves subtrees, so a
    /// container's children are NOT contiguous in the arena.
    pub next: u32,
    /// Operator lexeme that introduced this member, engine-faithful
    /// (CReader::GetToken evidence, sub_1029b61d0): `EQUAL` (0x0001,
    /// also for binary members), `GREATER_THAN` (0x01D3, `>`),
    /// `LESS_THAN` (0x01D4, `<`). `EXISTS_EQ` (0x0318) is emitted by the
    /// text lexer (`?=`, sub_1029ac340) but rejected by GetToken.
    /// `0` for bare array elements.
    pub op: u16,
}

impl Node {
    /// Node with the engine-default operator (EQUAL) — keeps
    /// construction sites terse.
    #[inline]
    pub fn member(
        key: u32,
        lex: u16,
        off: u32,
        len: u32,
        kid0: u32,
        nkids: u32,
        next: u32,
    ) -> Node {
        Node { key, lex, off, len, kid0, nkids, next, op: EQUAL }
    }

    /// Bare array element (`key == NONE`, no operator).
    #[inline]
    pub fn element(lex: u16, off: u32, len: u32, next: u32) -> Node {
        Node { key: NONE, lex, off, len, kid0: NONE, nkids: 0, next, op: 0 }
    }
}

#[inline]
pub fn rd16(data: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([data[o], data[o + 1]])
}

// ---------------------------------------------------------------------------
// Format
// ---------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// Career profile binary (no magic).
    PrBinary,
    /// `HOI4bin` save (binary, 7-byte magic).
    SaveBinary,
    /// `HOI4txt` save or any Clausewitz text file.
    Text,
}

impl Format {
    pub fn sniff(data: &[u8]) -> (Format, usize) {
        if data.starts_with(b"HOI4bin") {
            (Format::SaveBinary, 7)
        } else if data.starts_with(b"HOI4txt") {
            (Format::Text, 7)
        } else {
            (Format::PrBinary, 0)
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Format::PrBinary => "binary profile (.pr)",
            Format::SaveBinary => "binary save (HOI4bin)",
            Format::Text => "text (HOI4txt)",
        }
    }
}

// ---------------------------------------------------------------------------
// Decoded values
// ---------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Container(u32),
    Bool(bool),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    /// F32 fixed-point: CFixedPoint, i64 / 100,000 (5 decimals)
    F32(f64),
    /// F64 fixed-point: raw / 32768.0
    F64(f64),
    /// String content (quotes/escapes removed, lossy UTF-8).
    Str(String),
    /// Bare token id used as a value (binary).
    Token(u16),
    /// Bareword text value (text format).
    Bare(String),
}

impl Val {
    /// Equality against a plain string (for `name[tag=X]` matching).
    pub fn eq_str(&self, s: &str) -> bool {
        match self {
            Val::Str(v) | Val::Bare(v) => v == s,
            Val::Bool(v) => (*v as u8).to_string() == s,
            Val::I32(v) => v.to_string() == s,
            Val::U32(v) => v.to_string() == s,
            Val::I64(v) => v.to_string() == s,
            Val::U64(v) => v.to_string() == s,
            Val::F32(v) | Val::F64(v) => v.to_string() == s,
            Val::Token(_) | Val::Container(_) => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Child iterator
// ---------------------------------------------------------------------------
/// Iterator over the children of a node, following sibling links.
#[derive(Clone, Copy)]
pub struct Kids<'a> {
    doc: &'a Doc,
    cur: u32,
}

impl<'a> Iterator for Kids<'a> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.cur == NONE {
            return None;
        }
        let idx = self.cur as usize;
        self.cur = self.doc.nodes[idx].next;
        Some(idx)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, None)
    }
}

// ---------------------------------------------------------------------------
// Document
// ---------------------------------------------------------------------------
pub struct Doc {
    pub path: String,
    pub data: Vec<u8>,
    pub nodes: Vec<Node>,
    /// String-key arena (text format only).
    pub strkeys: Vec<Box<str>>,
    /// Binary string-key arena: (string lexeme, raw payload bytes).
    /// HOI4 saves contain members keyed by strings ("GER" = {...}, "0" = {...});
    /// raw bytes are kept for byte-perfect round-trips.
    pub binkeys: Vec<(u16, Vec<u8>)>,
    pub fmt: Format,
    /// Byte offset where content starts (after the magic).
    pub start: usize,
    pub tokens: Tokens,
}

impl Doc {
    pub fn root(&self) -> u32 {
        0
    }

    /// Child iterator of node `i` (follows sibling links; empty for leaves).
    pub fn kids(&self, i: u32) -> Kids<'_> {
        Kids {
            doc: self,
            cur: self.nodes[i as usize].kid0,
        }
    }

    /// Resolved key name of a node, or `None` for bare array elements.
    /// Unknown binary tokens render as `0x####`.
    pub fn key_display(&self, n: &Node) -> Option<String> {
        if n.key == NONE {
            return None;
        }
        if n.key & STRKEY != 0 {
            let idx = (n.key & !STRKEY) as usize;
            return Some(self.strkeys[idx].to_string());
        }
        if n.key & BINKEY != 0 {
            let idx = (n.key & !BINKEY) as usize;
            let (_, raw) = &self.binkeys[idx];
            return Some(String::from_utf8_lossy(raw).into_owned());
        }
        Some(self.tokens.name_or_hex(n.key as u16))
    }

    /// BORROWED key (no allocation — the evaluator's hot path): the
    /// token-table name, strkey or binkey slice.
    pub fn key_str<'a>(&'a self, n: &Node) -> Option<&'a str> {
        if n.key == NONE {
            return None;
        }
        if n.key & STRKEY != 0 {
            let idx = (n.key & !STRKEY) as usize;
            return Some(&*self.strkeys[idx]);
        }
        if n.key & BINKEY != 0 {
            let idx = (n.key & !BINKEY) as usize;
            let (_, raw) = &self.binkeys[idx];
            return std::str::from_utf8(raw).ok();
        }
        self.tokens.get(n.key as u16)
    }

    /// Is the node at `idx` a container?
    pub fn is_container(&self, idx: u32) -> bool {
        self.nodes[idx as usize].lex == OPEN
    }

    /// BORROWED string value (QUOTED/UNQUOTED + text T_STR/T_BARE)
    /// — no allocation on the hot path (escaped strings fall back to
    /// the owned decode — the rare path).
    pub fn val_str(&self, idx: u32) -> Option<&str> {
        let n = &self.nodes[idx as usize];
        match n.lex {
            QUOTED | UNQUOTED => {
                let s = (n.off + 4) as usize;
                std::str::from_utf8(&self.data[s..(n.off + n.len) as usize]).ok()
            }
            T_STR => {
                let s = (n.off + 1) as usize;
                let e = (n.off + n.len - 1) as usize;
                let b = &self.data[s..e];
                if b.contains(&b'\\') {
                    // escaped — the rare path: fall back
                    return None;
                }
                std::str::from_utf8(b).ok()
            }
            T_BARE => {
                let s = n.off as usize;
                std::str::from_utf8(&self.data[s..(n.off + n.len) as usize]).ok()
            }
            _ => None,
        }
    }

    /// Numeric value as f64 (I32/U32/I64/U64/F32/F64; text numbers)
    /// — no allocation.
    pub fn val_num(&self, idx: u32) -> Option<f64> {
        let n = &self.nodes[idx as usize];
        let s = (n.off + 2) as usize;
        match n.lex {
            I32 => Some(i32::from_le_bytes(self.data[s..s + 4].try_into().ok()?) as f64),
            U32 => Some(u32::from_le_bytes(self.data[s..s + 4].try_into().ok()?) as f64),
            I64 => Some(i64::from_le_bytes(self.data[s..s + 8].try_into().ok()?) as f64),
            U64 => Some(u64::from_le_bytes(self.data[s..s + 8].try_into().ok()?) as f64),
            F32 => {
                let x = i64::from_le_bytes(self.data[s..s + 8].try_into().ok()?);
                Some(x as f64 / 100_000.0)
            }
            F64 => {
                let x = i64::from_le_bytes(self.data[s..s + 8].try_into().ok()?);
                let v = x as f64 / 32768.0;
                Some((v * 100000.0).floor() / 100000.0)
            }
            QUOTED | UNQUOTED | T_BARE | T_STR => {
                self.val_str(idx).and_then(|t| t.parse().ok())
            }
            _ => None,
        }
    }

    /// Integer value — no allocation.
    pub fn val_int(&self, idx: u32) -> Option<i64> {
        let n = &self.nodes[idx as usize];
        let s = (n.off + 2) as usize;
        match n.lex {
            I32 => Some(i32::from_le_bytes(self.data[s..s + 4].try_into().ok()?) as i64),
            U32 => Some(u32::from_le_bytes(self.data[s..s + 4].try_into().ok()?) as i64),
            I64 => Some(i64::from_le_bytes(self.data[s..s + 8].try_into().ok()?)),
            F32 => {
                let x = i64::from_le_bytes(self.data[s..s + 8].try_into().ok()?);
                Some(x / 100_000)
            }
            BOOL => Some(self.data[s] as i64),
            QUOTED | UNQUOTED | T_BARE | T_STR => {
                self.val_str(idx).and_then(|t| t.parse().ok())
            }
            _ => None,
        }
    }

    /// Bool value (BOOL lex; also yes/no text) — no allocation.
    pub fn val_bool(&self, idx: u32) -> Option<bool> {
        let n = &self.nodes[idx as usize];
        let s = (n.off + 2) as usize;
        if n.lex == BOOL {
            return Some(self.data[s] != 0);
        }
        self.val_str(idx)
            .map(|t| matches!(t.to_ascii_lowercase().as_str(), "yes" | "true" | "1" | "on"))
    }

    /// BORROWED member iteration (the evaluator's hot path — the
    /// owned-Member iterator allocates a String per key + a decoded
    /// Val per member; this yields index/op/borrowed-key only).
    pub fn members_ro(&self, i: u32) -> RoMembers<'_> {
        RoMembers { doc: self, cur: self.nodes[i as usize].kid0 }
    }

    /// Same as `key_display` but returns `None` when the binary token has no
    /// name in the table (used by path resolution, which needs exact names).
    pub fn key_name(&self, n: &Node) -> Option<String> {
        if n.key == NONE {
            return None;
        }
        if n.key & STRKEY != 0 {
            let idx = (n.key & !STRKEY) as usize;
            return Some(self.strkeys[idx].to_string());
        }
        if n.key & BINKEY != 0 {
            let idx = (n.key & !BINKEY) as usize;
            let (_, raw) = &self.binkeys[idx];
            return Some(String::from_utf8_lossy(raw).into_owned());
        }
        self.tokens.get(n.key as u16).map(|s| s.to_string())
    }

    fn raw(&self, n: &Node) -> &[u8] {
        let s = n.off as usize;
        let e = (n.off + n.len) as usize;
        &self.data[s..e]
    }

    fn scalar_raw(&self, n: &Node) -> &[u8] {
        &self.raw(n)[2..]
    }

    fn string_raw(&self, n: &Node) -> &[u8] {
        &self.raw(n)[4..]
    }

    /// Decode the value of node `i`.
    pub fn decode(&self, i: u32) -> Val {
        let n = &self.nodes[i as usize];
        match n.lex {
            OPEN => Val::Container(self.nodes[i as usize].nkids),
            BOOL => Val::Bool(self.scalar_raw(n)[0] != 0),
            I32 => Val::I32(i32::from_le_bytes(self.scalar_raw(n)[0..4].try_into().unwrap())),
            U32 => Val::U32(u32::from_le_bytes(self.scalar_raw(n)[0..4].try_into().unwrap())),
            I64 => Val::I64(i64::from_le_bytes(self.scalar_raw(n)[0..8].try_into().unwrap())),
            U64 => Val::U64(u64::from_le_bytes(self.scalar_raw(n)[0..8].try_into().unwrap())),
            F32 => Val::F32(
                i64::from_le_bytes(self.scalar_raw(n)[0..8].try_into().unwrap()) as f64
                    / 100_000.0,
            ),
            F64 => {
                let v = i64::from_le_bytes(self.scalar_raw(n).try_into().unwrap()) as f64 / 32768.0;
                Val::F64((v * 100000.0).floor() / 100000.0)
            }
            QUOTED | UNQUOTED => Val::Str(String::from_utf8_lossy(self.string_raw(n)).into_owned()),
            T_STR => Val::Str(self.text_unescape(self.string_span(n))),
            T_BARE => Val::Bare(String::from_utf8_lossy(self.raw(n)).into_owned()),
            _ => Val::Token(n.lex),
        }
    }

    /// Inner bytes of a text-format quoted string (between the quotes).
    fn string_span(&self, n: &Node) -> &[u8] {
        let s = (n.off + 1) as usize;
        let e = (n.off + n.len - 1) as usize;
        &self.data[s..e]
    }

    fn text_unescape(&self, b: &[u8]) -> String {
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 2;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Human-readable value for display / `get` / csv export.
    pub fn plain(&self, i: u32) -> String {
        match self.decode(i) {
            Val::Container(n) => format!("{{ {n} }}"),
            Val::Bool(v) => (if v { "yes" } else { "no" }).to_string(),
            Val::I32(v) => v.to_string(),
            Val::U32(v) => v.to_string(),
            Val::I64(v) => v.to_string(),
            Val::U64(v) => v.to_string(),
            Val::F32(v) | Val::F64(v) => format!("{v}"),
            Val::Str(v) | Val::Bare(v) => v,
            Val::Token(id) => self.tokens.name_or_hex(id),
        }
    }

    /// Format type tag used by `show`/`export`.
    pub fn type_tag(&self, i: u32) -> &'static str {
        let n = &self.nodes[i as usize];
        match n.lex {
            OPEN => "container",
            _ => lex_name(n.lex),
        }
    }
}
