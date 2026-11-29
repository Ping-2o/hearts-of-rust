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

    /// Case-insensitive lookup.
    pub fn get(&self, key: &str) -> Option<&str> {
        if key.bytes().all(|b| !b.is_ascii_uppercase()) {
            self.entries.get(key).map(|s| s.as_str())
        } else {
            self.entries.get(&key.to_ascii_lowercase()).map(|s| s.as_str())
        }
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
