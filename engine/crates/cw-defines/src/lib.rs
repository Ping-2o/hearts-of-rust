//! cw-defines — Clausewitz defines loader (S2, PLAN.md §5).
//!
//! Ports the engine's defines-loading protocol, decompiled from
//! `hoi4/source/defines.cpp` (sub_100256d10, lines 226–259; see
//! analysis/decomp/defines/0x100256d10__Defines_Load.md):
//!
//! 1. enumerate `common/defines/*.lua` (sorted, ascending)
//! 2. execute each file into a fresh interpreter state; ANY failure
//!    aborts the whole load ("Defines won't be reloaded")
//! 3. the registry then reads every define from the globals the files
//!    assigned (`NDefines`, `NDefines_Graphics`, …)
//!
//! The engine embeds a full Lua interpreter (lua.org). The shipped
//! define files use only the subset implemented here: global table
//! constructors `Name = { … }`, nested tables, numbers (int/float/
//! negative/scientific), double-quoted strings, `true`/`false`,
//! `--` line comments, trailing commas. Anything beyond that subset
//! is a parse error — matching the engine's abort-on-error policy
//! (exotic mod Lua that computes defines at runtime is out of scope).

use std::collections::BTreeMap;
use std::path::Path;

/// A parsed Lua value from a defines file.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Table(BTreeMap<String, Value>),
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
}

#[derive(Debug)]
pub struct Error(pub String);

/// Merge table `src` into table `dst` (Lua `for k,v in pairs(src) do
/// dst[k] = v end` — the idiom the shipped defines files use to merge
/// `NDefines_Graphics` / `NDefines_CareerProfile` into `NDefines`).
fn merge_tables(dst: &mut BTreeMap<String, Value>, src: &BTreeMap<String, Value>) {
    for (k, v) in src {
        match (dst.get_mut(k), v) {
            (Some(Value::Table(d)), Value::Table(s)) => merge_tables(d, s),
            _ => {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for Error {}

/// All globals defined by the `*.lua` files in a defines directory.
#[derive(Debug, Default)]
pub struct Defines {
    globals: BTreeMap<String, Value>,
}

impl Defines {
    /// Engine-faithful load: every `*.lua` in `dir`, sorted; any
    /// parse error aborts the whole load.
    pub fn load_dir(dir: &Path) -> Result<Defines, Error> {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| Error(format!("read_dir {}: {e}", dir.display())))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.extension().map(|x| x == "lua").unwrap_or(false)
                    && p.is_file()
            })
            .collect();
        files.sort();
        let mut out = Defines::default();
        for path in &files {
            let src = std::fs::read_to_string(path)
                .map_err(|e| Error(format!("read {}: {e}", path.display())))?;
            let (globals, merges, err) = parse_file(&src);
            if let Some(e) = err {
                return Err(Error(format!(
                    "{}: {e} — defines won't be reloaded",
                    path.display()
                )));
            }
            for (k, v) in globals {
                out.globals.insert(k, v);
            }
            // Lua semantics: each file executes in the same state, so a
            // file's merge statements see earlier files' globals.
            for (src_g, dst_g) in merges {
                let Some(Value::Table(src_t)) = out.globals.get(&src_g).cloned() else {
                    return Err(Error(format!(
                        "{}: merge source global {src_g:?} not found",
                        path.display()
                    )));
                };
                let Some(Value::Table(dst_t)) = out.globals.get_mut(&dst_g) else {
                    return Err(Error(format!(
                        "{}: merge target global {dst_g:?} not found or not a table",
                        path.display()
                    )));
                };
                merge_tables(dst_t, &src_t);
            }
        }
        Ok(out)
    }

    /// Dotted-path lookup: `NDefines.NGame.SAVE_VERSION`.
    pub fn get(&self, path: &str) -> Option<&Value> {
        let mut cur = self.globals.get(path.split('.').next()?)?;
        for seg in path.split('.').skip(1) {
            cur = match cur {
                Value::Table(t) => t.get(seg)?,
                _ => return None,
            };
        }
        Some(cur)
    }

    pub fn globals(&self) -> &BTreeMap<String, Value> {
        &self.globals
    }

    /// Resolve a registry helper name (`N<GameSTART_DATE`,
    /// `NAIACCESS_SCORE_…`, `NCareerProfileBLITZ_…`) into the
    /// (global, category, key) it reads from. The C++ helper names
    /// (analysis/defines_names.txt, 4,368 entries from
    /// `NDefines::CDefineRegistryHelper_*`) concatenate
    /// `N` + category-table-name + key.
    pub fn resolve_helper(&self, name: &str) -> Option<(String, String, String)> {
        for global in ["NDefines", "NDefines_CareerProfile", "NDefines_Graphics"] {
            let Some(Value::Table(cats)) = self.globals.get(global) else {
                continue;
            };
            // longest category name first (e.g. NAI vs NAVAL…)
            let mut cat_names: Vec<&String> = cats.keys().collect();
            cat_names.sort_by_key(|k| std::cmp::Reverse(k.len()));
            for cat in cat_names {
                if let Some(rest) = name.strip_prefix(cat.as_str()) {
                    if !rest.is_empty()
                        && cats[cat].as_table().map(|t| t.contains_key(rest)).unwrap_or(false)
                    {
                        return Some((global.into(), cat.clone(), rest.into()));
                    }
                }
            }
        }
        None
    }
}

impl Value {
    pub fn as_table(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Table(t) => Some(t),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Lua-subset parser
// ---------------------------------------------------------------------------
struct Parser<'a> {
    b: &'a [u8],
    o: usize,
}

fn parse_file(src: &str) -> (BTreeMap<String, Value>, Vec<(String, String)>, Option<String>) {
    let mut p = Parser { b: src.as_bytes(), o: 0 };
    let mut globals = BTreeMap::new();
    let mut merges: Vec<(String, String)> = Vec::new();
    loop {
        p.ws();
        if p.o >= p.b.len() {
            return (globals, merges, None);
        }
        match p.ident().as_deref() {
            Ok("for") => match parse_for_merge(&mut p) {
                Ok((src, dst)) => merges.push((src, dst)),
                Err(e) => return (globals, merges, Some(e)),
            },
            Ok(name) => {
                p.ws();
                if !p.eat(b'=') {
                    return (
                        globals,
                        merges,
                        Some(format!("expected '=' after global {name:?}")),
                    );
                }
                p.ws();
                match p.value() {
                    Ok(v) => {
                        globals.insert(name.to_string(), v);
                    }
                    Err(e) => return (globals, merges, Some(e)),
                }
                // trailing separators between top-level statements
                p.ws();
                if !p.eat(b';') {
                    // Lua allows no separator between statements
                }
            }
            Err(e) => return (globals, merges, Some(e.clone())),
        }
    }
}

/// Parse the single `for` idiom the shipped defines files use:
/// `for k,v in pairs( SRC ) do DST[k] = v end` → (SRC, DST).
/// Anything else in a `for` is outside the defines subset.
fn parse_for_merge(p: &mut Parser<'_>) -> Result<(String, String), String> {
    let tok = |what: &str, p: &mut Parser<'_>| -> Result<String, String> {
        p.ws();
        let save = p.o;
        match p.ident() {
            Ok(s) => Ok(s),
            Err(e) => Err(format!("expected {what}: {e} (at byte {save})")),
        }
    };
    let k = tok("loop var 'k'", p)?;
    if k != "k" {
        return Err(format!("unsupported loop variable {k:?}"));
    }
    p.ws();
    if !p.eat(b',') {
        return Err("expected ',' in for k,v".into());
    }
    let v = tok("loop var 'v'", p)?;
    if v != "v" {
        return Err(format!("unsupported loop variable {v:?}"));
    }
    let inw = tok("'in'", p)?;
    if inw != "in" {
        return Err("expected 'in'".into());
    }
    let pairs = tok("'pairs'", p)?;
    if pairs != "pairs" {
        return Err(format!("unsupported iterator {pairs:?} (only pairs)")  );
    }
    p.ws();
    if !p.eat(b'(') {
        return Err("expected '(' after pairs".into());
    }
    let src = tok("pairs() argument", p)?;
    p.ws();
    if !p.eat(b')') {
        return Err("expected ')'".into());
    }
    let do_w = tok("'do'", p)?;
    if do_w != "do" {
        return Err("expected 'do'".into());
    }
    let dst = tok("merge target", p)?;
    p.ws();
    if !p.eat(b'[') || tok("index 'k'", p)?.as_str() != "k" || !p.eat(b']') {
        return Err("expected '[k]' in merge loop".into());
    }
    p.ws();
    if !p.eat(b'=') {
        return Err("expected '=' in merge loop".into());
    }
    let vw = tok("value 'v'", p)?;
    if vw != "v" {
        return Err("expected 'v'".into());
    }
    let end_w = tok("'end'", p)?;
    if end_w != "end" {
        return Err("expected 'end'".into());
    }
    Ok((src, dst))
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        loop {
            while self.o < self.b.len() && (self.b[self.o] as char).is_ascii_whitespace() {
                self.o += 1;
            }
            if self.o + 1 < self.b.len() && &self.b[self.o..self.o + 2] == b"--" {
                if self.o + 3 < self.b.len() && &self.b[self.o + 2..self.o + 4] == b"[[" {
                    // Lua long comment: --[[ … ]]
                    let body = &self.b[self.o + 4..];
                    match body.windows(2).position(|w| w == b"]]") {
                        Some(p) => self.o = self.o + 4 + p + 2,
                        None => {
                            self.o = self.b.len();
                            return;
                        }
                    }
                } else {
                    while self.o < self.b.len() && self.b[self.o] != b'\n' {
                        self.o += 1;
                    }
                }
            } else {
                return;
            }
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.o < self.b.len() && self.b[self.o] == c {
            self.o += 1;
            true
        } else {
            false
        }
    }

    fn ident(&mut self) -> Result<String, String> {
        let start = self.o;
        while self.o < self.b.len()
            && (self.b[self.o].is_ascii_alphanumeric() || self.b[self.o] == b'_')
        {
            self.o += 1;
        }
        if self.o == start {
            return Err(format!("expected identifier at byte {start}"));
        }
        Ok(String::from_utf8_lossy(&self.b[start..self.o]).into_owned())
    }

    fn value(&mut self) -> Result<Value, String> {
        let primary = self.primary()?;
        self.expr_tail(primary)
    }

    /// Simple left-associative arithmetic (`7 * 24`, `1 + 2`, …),
    /// which the engine evaluates via real Lua.
    fn expr_tail(&mut self, mut lhs: Value) -> Result<Value, String> {
        loop {
            self.ws();
            if self.o >= self.b.len() {
                return Ok(lhs);
            }
            let op = self.b[self.o];
            if !matches!(op, b'*' | b'/' | b'%' | b'+' | b'-') {
                return Ok(lhs);
            }
            // (a `--` here was already consumed as a comment by ws())
            self.o += 1;
            self.ws();
            let rhs = self.primary()?;
            lhs = match (&lhs, &rhs) {
                (Value::Int(a), Value::Int(b)) => Value::Int(match op {
                    b'*' => a.wrapping_mul(*b),
                    b'+' => a.wrapping_add(*b),
                    b'-' => a.wrapping_sub(*b),
                    b'%' => {
                        if *b == 0 {
                            return Err("modulo by zero".into());
                        }
                        a % b
                    }
                    _ => {
                        if *b == 0 {
                            return Err("division by zero".into());
                        }
                        a / b
                    }
                }),
                _ => {
                    let a = match lhs {
                        Value::Int(i) => i as f64,
                        Value::Float(f) => f,
                        _ => return Err("non-numeric operand".into()),
                    };
                    let b = match rhs {
                        Value::Int(i) => i as f64,
                        Value::Float(f) => f,
                        _ => return Err("non-numeric operand".into()),
                    };
                    Value::Float(match op {
                        b'*' => a * b,
                        b'+' => a + b,
                        b'-' => a - b,
                        _ => {
                            if b == 0.0 {
                                return Err("division by zero".into());
                            }
                            a / b
                        }
                    })
                }
            };
        }
    }

    fn primary(&mut self) -> Result<Value, String> {
        if self.o >= self.b.len() {
            return Err("unexpected EOF".into());
        }
        match self.b[self.o] {
            b'{' => self.table(),
            b'"' | b'\'' => self.string(),
            b'-' | b'0'..=b'9' => self.number(),
            _ => {
                let w = self.ident()?;
                match w.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    _ => Err(format!("unsupported value token {w:?}")),
                }
            }
        }
    }

    fn table(&mut self) -> Result<Value, String> {
        self.o += 1; // '{'
        let mut t = BTreeMap::new();
        let mut array_len = 0u64;
        loop {
            self.ws();
            if self.o >= self.b.len() {
                return Err("unterminated table".into());
            }
            if self.eat(b'}') {
                return Ok(Value::Table(t));
            }
            // Lua table entries: `key = value` or positional values
            // (implicit integer keys [1], [2], … — e.g.
            // GAME_SPEED_SECONDS = { 2.0, 0.5, 0.2, 0.1, 0.0 }).
            let next = self.b[self.o];
            if next.is_ascii_alphabetic() || next == b'_' {
                let save = self.o;
                let key = self.ident().map_err(|e| format!("in table key: {e}"))?;
                self.ws();
                if self.eat(b'=') {
                    self.ws();
                    let v = self.value().map_err(|e| format!("key {key:?}: {e}"))?;
                    t.insert(key, v);
                    self.ws();
                    if !self.eat(b',') {
                        self.eat(b';');
                    }
                    continue;
                }
                // bareword positional value (true/false)
                self.o = save;
            }
            array_len += 1;
            let v = self.value().map_err(|e| format!("array entry {array_len}: {e}"))?;
            t.insert(array_len.to_string(), v);
            self.ws();
            if !self.eat(b',') {
                self.eat(b';');
            }
        }
    }

    fn string(&mut self) -> Result<Value, String> {
        let quote = self.b[self.o];
        self.o += 1;
        let mut out = Vec::new();
        while self.o < self.b.len() && self.b[self.o] != quote {
            let c = self.b[self.o];
            if c == b'\\' && self.o + 1 < self.b.len() {
                out.push(self.b[self.o + 1]);
                self.o += 2;
            } else {
                out.push(c);
                self.o += 1;
            }
        }
        if self.o >= self.b.len() {
            return Err("unterminated string".into());
        }
        self.o += 1; // closing '"'
        Ok(Value::Str(String::from_utf8_lossy(&out).into_owned()))
    }

    fn number(&mut self) -> Result<Value, String> {
        let start = self.o;
        if self.eat(b'-') {
            self.eat(b'-'); // tolerate '--' already consumed as comment; not reached
        }
        while self.o < self.b.len()
            && (self.b[self.o].is_ascii_digit()
                || matches!(self.b[self.o], b'.' | b'e' | b'E' | b'+' | b'-' | b'x' | b'a'..=b'f' | b'A'..=b'F'))
        {
            // only allow +-/eE after e/E or in hex; keep it simple:
            // accept the common numeric forms; reject garbage later
            let c = self.b[self.o];
            if matches!(c, b'+' | b'-') && !matches!(self.b[self.o - 1], b'e' | b'E') {
                break;
            }
            self.o += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.o]).unwrap_or("");
        if s.is_empty() {
            return Err(format!("bad number at byte {start}"));
        }
        if s.contains('.') || s.contains('e') || s.contains('E') {
            s.parse::<f64>()
                .map(Value::Float)
                .map_err(|e| format!("bad float {s:?}: {e}"))
        } else {
            s.parse::<i64>()
                .map(Value::Int)
                .map_err(|e| format!("bad int {s:?}: {e}"))
        }
    }
}
