//! The localization database: `localisation/<lang>/*.yml`.
//!
//! Shipped format (evidence: every file in
//! `localisation/english/`): UTF-8 with BOM, first non-empty line
//! is the language header `l_english:`, entries are
//! `KEY: "value"` or `KEY:<version> "value"` (a numeric
//! mod-priority suffix), `#` starts a comment, `\"` and `\n` are
//! the escapes, and `§X … §!` are color codes resolved at draw
//! time (see `textcolors` in core.gfx — the §-palette lives in
//! the font layer, not here).
//!
//! Duplicate keys: the LAST definition wins (assumption; the
//! engine's mod-merge is last-wins by file order — LEDGERED for
//! decompile pinning).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default, Debug)]
pub struct LocDb {
    /// lowercased key → the localized string (the engine's lookup
    /// is case-insensitive against shipped uppercase keys —
    /// LEDGERED assumption).
    pub entries: HashMap<String, String>,
    pub files: usize,
    pub lines: usize,
    pub parse_errors: Vec<String>,
}

struct LocFileOutcome {
    entries: Vec<(String, String)>,
    lines: usize,
}

impl LocDb {
    /// Load every `*.yml` in `localisation/<lang>/` (sorted —
    /// parallelized across CPU cores with deterministic sorted-path
    /// last-wins merge order).
    pub fn load_language(game_dir: &Path, lang: &str) -> Result<LocDb, String> {
        let dir = game_dir.join("localisation").join(lang);
        let mut files: Vec<_> = crate::gui::walk(&dir, "yml");
        files.sort();

        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(files.len().max(1));
        let next = AtomicUsize::new(0);
        let per_thread: Vec<Vec<(usize, Result<LocFileOutcome, String>)>> =
            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(n_threads);
                for _ in 0..n_threads {
                    handles.push(s.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            if i >= files.len() {
                                break;
                            }
                            local.push((i, parse_loc_file(&files[i])));
                        }
                        local
                    }));
                }
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });

        let mut ordered: Vec<(usize, Result<LocFileOutcome, String>)> =
            per_thread.into_iter().flatten().collect();
        ordered.sort_unstable_by_key(|(i, _)| *i);

        let mut db = LocDb {
            entries: HashMap::with_capacity(200_000),
            files: 0,
            lines: 0,
            parse_errors: Vec::new(),
        };
        for (_, res) in ordered {
            match res {
                Ok(outcome) => {
                    db.files += 1;
                    db.lines += outcome.lines;
                    for (k, v) in outcome.entries {
                        db.entries.insert(k, v);
                    }
                }
                Err(e) => db.parse_errors.push(e),
            }
        }
        Ok(db)
    }

    pub fn load_file(&mut self, path: &Path) -> Result<(), String> {
        let outcome = parse_loc_file(path)?;
        self.files += 1;
        self.lines += outcome.lines;
        for (k, v) in outcome.entries {
            self.entries.insert(k, v);
        }
        Ok(())
    }

    /// Insert or overwrite a localization entry (key stored lowercased).
    pub fn insert(&mut self, key: &str, value: impl Into<String>) {
        self.entries.insert(key.to_ascii_lowercase(), value.into());
    }

    /// Case-insensitive lookup.
    pub fn get(&self, key: &str) -> Option<&str> {
        if key.bytes().all(|b| !b.is_ascii_uppercase()) {
            self.entries.get(key).map(|s| s.as_str())
        } else {
            self.entries.get(&key.to_ascii_lowercase()).map(|s| s.as_str())
        }
    }

    /// Look up `key` in the database and dynamically expand `$VAR$` / `$KEY|FMT$`
    /// substitutions and `[Scripted.Command]` expressions using `ctx`.
    ///
    /// Missing keys return `key` unchanged (Clausewitz fallback convention).
    pub fn format(&self, key: &str, ctx: &dyn LocContext) -> String {
        let Some(raw) = self.get(key) else {
            return key.to_string();
        };
        let mut visiting = vec![key.to_ascii_lowercase()];
        self.expand_inner(raw, ctx, 0, &mut visiting)
    }

    /// Expand `$VAR$` / `$KEY|FMT$` substitutions and `[Scripted.Command]`
    /// expressions inside an already-fetched string `text`.
    ///
    /// Recursion is bounded to [`MAX_LOC_DEPTH`] (8) with active-key cycle
    /// detection so self-referential entries never loop or panic.
    pub fn expand_text(&self, text: &str, ctx: &dyn LocContext) -> String {
        let mut visiting = Vec::new();
        self.expand_inner(text, ctx, 0, &mut visiting)
    }

    fn expand_inner(
        &self,
        text: &str,
        ctx: &dyn LocContext,
        depth: usize,
        visiting: &mut Vec<String>,
    ) -> String {
        if depth >= MAX_LOC_DEPTH || (!text.contains('$') && !text.contains('[')) {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let bytes = text.as_bytes();
        let mut i = 0usize;

        while i < bytes.len() {
            match bytes[i] {
                b'$' => {
                    if let Some((end, key, spec)) = parse_dollar_token(text, i) {
                        if let Some(resolved) = self.resolve_dollar(key, ctx, depth, visiting) {
                            match spec {
                                Some(s) if !s.is_empty() => out.push_str(&apply_loc_format(&resolved, s)),
                                _ => out.push_str(&resolved),
                            }
                        } else {
                            out.push_str(&text[i..=end]);
                        }
                        i = end + 1;
                    } else {
                        out.push('$');
                        i += 1;
                    }
                }
                b'[' => {
                    if let Some(rel_end) = text[i + 1..].find(']') {
                        let end = i + 1 + rel_end;
                        let inner = &text[i + 1..end];
                        if let Some(resolved) = self.resolve_bracket(inner, ctx, depth, visiting) {
                            out.push_str(&resolved);
                        } else if inner.contains('$') && depth + 1 < MAX_LOC_DEPTH {
                            let expanded_inner =
                                self.expand_inner(inner, ctx, depth + 1, visiting);
                            if let Some(resolved) = self.resolve_bracket(
                                &expanded_inner,
                                ctx,
                                depth + 1,
                                visiting,
                            ) {
                                out.push_str(&resolved);
                            } else {
                                out.push('[');
                                out.push_str(&expanded_inner);
                                out.push(']');
                            }
                        } else {
                            out.push_str(&text[i..=end]);
                        }
                        i = end + 1;
                    } else {
                        out.push('[');
                        i += 1;
                    }
                }
                _ => {
                    let ch = text[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
        out
    }

    fn resolve_dollar(
        &self,
        key: &str,
        ctx: &dyn LocContext,
        depth: usize,
        visiting: &mut Vec<String>,
    ) -> Option<String> {
        let lower = key.to_ascii_lowercase();
        if visiting.iter().any(|k| k == &lower) {
            return None;
        }
        let raw = if let Some(v) = ctx.resolve_var(key) {
            v
        } else {
            self.get(key)?.to_string()
        };
        if depth + 1 < MAX_LOC_DEPTH && (raw.contains('$') || raw.contains('[')) {
            visiting.push(lower);
            let expanded = self.expand_inner(&raw, ctx, depth + 1, visiting);
            visiting.pop();
            Some(expanded)
        } else {
            Some(raw)
        }
    }

    fn resolve_bracket(
        &self,
        inner: &str,
        ctx: &dyn LocContext,
        depth: usize,
        visiting: &mut Vec<String>,
    ) -> Option<String> {
        if inner.is_empty() {
            return None;
        }
        let (raw, spec) = if let Some(val) = ctx.resolve_command(inner) {
            (val, None)
        } else if let Some((cmd_part, fmt_spec)) = inner.split_once('|') {
            let val = ctx.resolve_command(cmd_part)?;
            (val, Some(fmt_spec))
        } else {
            return None;
        };
        let expanded = if depth + 1 < MAX_LOC_DEPTH && (raw.contains('$') || raw.contains('[')) {
            self.expand_inner(&raw, ctx, depth + 1, visiting)
        } else {
            raw
        };
        Some(match spec {
            Some(s) if !s.is_empty() => apply_loc_format(&expanded, s),
            _ => expanded,
        })
    }
}

/// Maximum recursive expansion depth for `$KEY$` / `[...]` localisation chains.
pub const MAX_LOC_DEPTH: usize = 8;

/// Dynamic context for resolving `[Scripted.Command]` and `$VAR$` tokens during
/// [`LocDb::format`] / [`LocDb::expand_text`].
pub trait LocContext {
    /// Resolve a bracketed localisation command such as `Root.GetName`,
    /// `Root.GetNameDef`, `Root.GetAdjective`, `Root.GetLeader`,
    /// `Root.GetRulingIdeology`, `From.GetName`, `This.GetName`,
    /// `GetDateText`, `GetYear`, or `?var_name`.
    fn resolve_command(&self, cmd: &str) -> Option<String>;

    /// Resolve a runtime `$VAR$` parameter such as `COUNTRY`, `AMOUNT`, or `DAYS`.
    fn resolve_var(&self, name: &str) -> Option<String>;
}

/// Empty [`LocContext`] that resolves neither commands nor runtime variables
/// (useful when expanding static `$KEY$` cross-references inside a [`LocDb`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct EmptyLocContext;

impl LocContext for EmptyLocContext {
    fn resolve_command(&self, _cmd: &str) -> Option<String> {
        None
    }

    fn resolve_var(&self, _name: &str) -> Option<String> {
        None
    }
}

/// Simple [`HashMap`]-backed [`LocContext`] for UI panels and unit tests.
///
/// Lookups try an exact match first and fall back to ASCII case-insensitive
/// matching. Bracketed `[?var_name]` commands automatically fall back to `vars`.
#[derive(Clone, Debug, Default)]
pub struct MapLocContext<'a> {
    pub vars: HashMap<&'a str, String>,
    pub commands: HashMap<&'a str, String>,
}

impl<'a> MapLocContext<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_vars(vars: HashMap<&'a str, String>) -> Self {
        Self { vars, commands: HashMap::new() }
    }

    pub fn with_var(mut self, key: &'a str, val: impl Into<String>) -> Self {
        self.vars.insert(key, val.into());
        self
    }

    pub fn with_command(mut self, cmd: &'a str, val: impl Into<String>) -> Self {
        self.commands.insert(cmd, val.into());
        self
    }

    pub fn insert_var(&mut self, key: &'a str, val: impl Into<String>) {
        self.vars.insert(key, val.into());
    }

    pub fn insert_command(&mut self, cmd: &'a str, val: impl Into<String>) {
        self.commands.insert(cmd, val.into());
    }
}

impl<'a> LocContext for MapLocContext<'a> {
    fn resolve_command(&self, cmd: &str) -> Option<String> {
        if let Some(v) = self.commands.get(cmd) {
            return Some(v.clone());
        }
        if let Some((_, v)) = self.commands.iter().find(|(k, _)| k.eq_ignore_ascii_case(cmd)) {
            return Some(v.clone());
        }
        if let Some(var_name) = cmd.strip_prefix('?') {
            return self.resolve_var(var_name);
        }
        None
    }

    fn resolve_var(&self, name: &str) -> Option<String> {
        if let Some(v) = self.vars.get(name) {
            return Some(v.clone());
        }
        self.vars
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
}

/// Parse a `$KEY$` or `$KEY|SPEC$` token starting at byte index `start` (which points at `$`).
/// Returns `(closing_dollar_idx, key, optional_spec)`.
fn parse_dollar_token(s: &str, start: usize) -> Option<(usize, &str, Option<&str>)> {
    let rest = &s[start + 1..];
    let rel_end = rest.find('$')?;
    if rel_end == 0 {
        return None;
    }
    let body = &rest[..rel_end];
    if body.contains('\n') || body.contains('\r') {
        return None;
    }
    let (key, spec) = match body.split_once('|') {
        Some((k, sp)) => (k, Some(sp)),
        None => (body, None),
    };
    if key.is_empty() || key.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    Some((start + 1 + rel_end, key, spec))
}

/// Apply Clausewitz localisation format specifiers (`$VAL|SPEC$`):
/// - `0..=9`: decimal places
/// - `%`: percentage (scales numeric ratios by 100 unless already suffixed with `%`, appends `%`)
/// - `*`: compact K/M suffix for large numbers
/// - `=`: explicit `+` prefix on positive numbers
/// - `+`: positive = `§G`, negative = `§R`
/// - `-`: negative = `§G`, positive = `§R`
/// - Color letter (`Y`, `H`, `G`, `R`, `W`, `B`, `C`, `O`, `T`, `L`, `g`, `b`, …): wraps in `§<c>…§!`
///
/// Evidence: shipped `localisation/english/*.yml` (`$VAL|+=%0$`, `$VAL|+0%$`, `$VAL|Y$`,
/// `$CAP|*H$`, `$VALUE|H=2$`).
pub fn apply_loc_format(val: &str, spec: &str) -> String {
    let mut precision: Option<usize> = None;
    let mut is_percent = false;
    let mut is_compact = false;
    let mut show_plus_sign = false;
    let mut pos_good = false;
    let mut neg_good = false;
    let mut explicit_color: Option<char> = None;

    for ch in spec.chars() {
        match ch {
            '0'..='9' => precision = Some((ch as u8 - b'0') as usize),
            '%' => is_percent = true,
            '*' => is_compact = true,
            '=' => show_plus_sign = true,
            '+' => pos_good = true,
            '-' => neg_good = true,
            c if c.is_ascii_alphabetic() => explicit_color = Some(c),
            _ => {}
        }
    }

    let trimmed = val.trim();
    let (num_str, already_pct) = match trimmed.strip_suffix('%') {
        Some(s) => (s.trim(), true),
        None => (trimmed, false),
    };

    let (formatted, color) = if let Ok(num) = num_str.parse::<f64>() {
        let mut display = if is_percent && !already_pct {
            num * 100.0
        } else {
            num
        };

        let mut suffix = "";
        if is_compact && !is_percent {
            let abs = display.abs();
            if abs >= 1_000_000.0 {
                display /= 1_000_000.0;
                suffix = "M";
            } else if abs >= 1_000.0 {
                display /= 1_000.0;
                suffix = "K";
            }
        }

        let mut num_out = if let Some(p) = precision {
            format!("{display:.p$}")
        } else if is_percent || !suffix.is_empty() {
            if (display - display.round()).abs() < 1e-6 {
                format!("{:.0}", display)
            } else {
                format!("{:.1}", display)
            }
        } else {
            trimmed.to_string()
        };

        if show_plus_sign && num > 0.0 && !num_out.starts_with('+') && !num_out.starts_with('-') {
            num_out.insert(0, '+');
        }
        if !suffix.is_empty() {
            num_out.push_str(suffix);
        }
        if is_percent && !num_out.ends_with('%') {
            num_out.push('%');
        }

        let col = explicit_color.or_else(|| {
            if pos_good {
                if num > 0.0 {
                    Some('G')
                } else if num < 0.0 {
                    Some('R')
                } else {
                    None
                }
            } else if neg_good {
                if num < 0.0 {
                    Some('G')
                } else if num > 0.0 {
                    Some('R')
                } else {
                    None
                }
            } else {
                None
            }
        });
        (num_out, col)
    } else {
        (val.to_string(), explicit_color)
    };

    match color {
        Some(c) => format!("§{c}{formatted}§!"),
        None => formatted,
    }
}

fn parse_loc_file(path: &Path) -> Result<LocFileOutcome, String> {
    let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // strip the UTF-8 BOM the shipped files carry
    let data: &[u8] = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
    let text = std::str::from_utf8(data)
        .map_err(|e| format!("{}: not utf-8: {e}", path.display()))?;
    let mut entries = Vec::with_capacity(text.len() / 48);
    let mut lines = 0usize;
    for line in text.lines() {
        if let Some((k, v)) = parse_line(line) {
            lines += 1;
            entries.push((k, v));
        }
    }
    Ok(LocFileOutcome { entries, lines })
}

#[inline]
fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    if line.starts_with("l_") && line.ends_with(':') {
        return None; // the language header
    }
    let colon = line.find(':')?;
    let key = line[..colon].trim();
    if key.is_empty() {
        return None;
    }
    let mut rest = line[colon + 1..].trim_start();
    // Skip optional numeric version suffix (`KEY:0 "text"` / `KEY:12 "text"`)
    // without allocating.
    let digit_end = rest
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(rest.len());
    if digit_end > 0 {
        rest = rest[digit_end..].trim_start();
    }
    let value = parse_quoted(rest)??;
    Some((key.to_ascii_lowercase(), value))
}

/// `"…"` with `\"` and `\n` escapes → `Some(Some(value))`.
/// A key with no opening quote yet → `None`.
#[inline]
fn parse_quoted(s: &str) -> Option<Option<String>> {
    let q = s.find('"')?;
    let body = &s[q + 1..];
    let bytes = body.as_bytes();
    // Fast path: no backslash before the closing quote (or end of line).
    match bytes.iter().position(|&b| b == b'"' || b == b'\\') {
        Some(pos) if bytes[pos] == b'"' => return Some(Some(body[..pos].to_string())),
        None => return Some(Some(body.to_string())),
        Some(_) => {}
    }
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(Some(out)),
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            },
            _ => out.push(c),
        }
    }
    Some(Some(out)) // unterminated (should not ship, but keep it)
}

/// A styled text run: the §-code state machine over a localized
/// string → per-segment color + text. `§Y…§!` switches to the
/// `textcolors` palette entry `Y`, `§!` restores the base color.
/// Unknown codes (`§z`) are skipped as markers.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    /// the § palette key active for this run ('None' = the base
    /// color).
    pub color: Option<char>,
    pub text: String,
}

/// Split a localized string into color runs.
pub fn styled_runs(s: &str) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let mut cur_color: Option<char> = None;
    let mut buf = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§' {
            let code = chars.next();
            match code {
                Some('!') => {
                    if !buf.is_empty() {
                        runs.push(TextRun { color: cur_color, text: std::mem::take(&mut buf) });
                    }
                    cur_color = None;
                }
                Some(k) => {
                    if !buf.is_empty() {
                        runs.push(TextRun { color: cur_color, text: std::mem::take(&mut buf) });
                    }
                    cur_color = Some(k);
                }
                None => buf.push('§'),
            }
        } else {
            buf.push(c);
        }
    }
    if !buf.is_empty() {
        runs.push(TextRun { color: cur_color, text: buf });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_dollar_key_and_var_precedence() {
        let mut db = LocDb::default();
        db.insert("GREETING", "Welcome to $COUNTRY_LABEL$, $TITLE$!");
        db.insert("COUNTRY_LABEL", "$COUNTRY|Y$ ($TAG$)");
        db.insert("TITLE", "Commander");
        db.insert("TAG", "GER");

        let ctx = MapLocContext::new()
            .with_var("COUNTRY", "German Reich")
            // Runtime var overrides LocDb entry of the same name
            .with_var("TITLE", "Field Marshal");

        let out = db.format("GREETING", &ctx);
        assert_eq!(out, "Welcome to §YGerman Reich§! (GER), Field Marshal!");

        // Missing key returns key verbatim
        assert_eq!(db.format("MISSING_KEY", &ctx), "MISSING_KEY");
    }

    #[test]
    fn format_specifiers_percent_sign_color_and_compact() {
        let db = LocDb::default();
        let ctx = MapLocContext::new()
            .with_var("POS", "0.25")
            .with_var("NEG", "-0.15")
            .with_var("BIG", "250000")
            .with_var("NAME", "Berlin");

        assert_eq!(db.expand_text("$POS|+0%$", &ctx), "§G25%§!");
        assert_eq!(db.expand_text("$POS|+=0%$", &ctx), "§G+25%§!");
        assert_eq!(db.expand_text("$NEG|+0%$", &ctx), "§R-15%§!");
        assert_eq!(db.expand_text("$NEG|-=0%$", &ctx), "§G-15%§!");
        assert_eq!(db.expand_text("$POS|-=1%$", &ctx), "§R+25.0%§!");
        assert_eq!(db.expand_text("$NAME|Y$", &ctx), "§YBerlin§!");
        assert_eq!(db.expand_text("$BIG|*H$", &ctx), "§H250K§!");
        // Empty specifier after pipe is a no-op (e.g. shipped `$MAXVALUE|$`)
        assert_eq!(db.expand_text("$NAME|$", &ctx), "Berlin");
    }

    #[test]
    fn scripted_bracket_commands_and_unknown_preservation() {
        let mut db = LocDb::default();
        db.insert(
            "EVENT_DESC",
            "[Root.GetName] ([Root.GetAdjective]) led by [Root.GetLeader] in [GetYear]: [?bonus|+=0%] vs [Unknown.Cmd]",
        );
        let ctx = MapLocContext::new()
            .with_command("Root.GetName", "Germany")
            .with_command("Root.GetAdjective", "German")
            .with_command("Root.GetLeader", "Adolf Hitler")
            .with_command("GetYear", "1936")
            .with_var("bonus", "0.10");

        let out = db.format("EVENT_DESC", &ctx);
        assert_eq!(
            out,
            "Germany (German) led by Adolf Hitler in 1936: §G+10%§! vs [Unknown.Cmd]"
        );

        // Unterminated brackets / stray dollars never panic
        assert_eq!(
            db.expand_text("Price $5 and [unclosed", &ctx),
            "Price $5 and [unclosed"
        );
    }

    #[test]
    fn cycle_and_max_depth_protection() {
        let mut db = LocDb::default();
        db.insert("A", "[$B$]");
        db.insert("B", "$A$");
        db.insert("SELF", "loop $SELF$");

        // Direct and mutual cycles terminate cleanly
        assert_eq!(db.format("SELF", &EmptyLocContext), "loop $SELF$");
        assert_eq!(db.format("A", &EmptyLocContext), "[$A$]");

        // Sequential reuse of the same key is NOT a cycle
        db.insert("WORD", "tank");
        db.insert("PAIR", "$WORD$ + $WORD$");
        assert_eq!(db.format("PAIR", &EmptyLocContext), "tank + tank");

        // Chain deeper than MAX_LOC_DEPTH stops cleanly without panic
        for i in 0..12 {
            db.insert(&format!("K{i}"), format!("$K{}$", i + 1));
        }
        db.insert("K12", "END");
        let deep = db.format("K0", &EmptyLocContext);
        assert!(deep.starts_with("$K"), "expected depth guard to halt chain, got {deep}");
    }

    #[test]
    fn styled_runs_still_compatible_with_expanded_text() {
        let db = LocDb::default();
        let ctx = MapLocContext::new().with_var("VAL", "0.20");
        let expanded = db.expand_text("Factory Output: $VAL|+=0%$", &ctx);
        let runs = styled_runs(&expanded);
        assert_eq!(
            runs,
            vec![
                TextRun { color: None, text: "Factory Output: ".into() },
                TextRun { color: Some('G'), text: "+20%".into() },
            ]
        );
    }
}
