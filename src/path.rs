//! Path addressing over the node arena.
//!
//! Grammar (segments joined with `.`):
//!
//! ```text
//! name          object member key (resolved token name; 0x#### also accepted)
//! name[i]       i-th child of the (first) member `name`     (Python parity)
//! name#[i]      i-th occurrence of member `name` among siblings (new)
//! [i]           i-th bare array element
//! name[tag=GER] member `name`'s child record whose `tag` == "GER" (Python parity)
//! ```

use crate::model::{Doc, NONE};

/// Resolve `path` to a node index. Empty path resolves to the root (0).
pub fn resolve(doc: &Doc, path: &str) -> Result<u32, String> {
    let mut cur: u32 = 0;
    for seg in path.split('.').filter(|s| !s.is_empty()) {
        cur = select(doc, cur, seg).map_err(|e| format!("{e} (in path segment {seg:?})"))?;
    }
    Ok(cur)
}

fn is_container(doc: &Doc, i: u32) -> bool {
    doc.nodes[i as usize].lex == crate::model::OPEN
}

/// Strip surrounding quotes from a path segment name.
fn unquote(s: &str) -> &str {
    let s = s.trim();
    if s.len() >= 2
        && (s.starts_with('"') || s.starts_with('\''))
        && s.ends_with(s.as_bytes()[0] as char)
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn key_matches(doc: &Doc, node_idx: usize, name: &str) -> bool {
    let n = &doc.nodes[node_idx];
    if n.key == NONE {
        return false;
    }
    match doc.key_name(n) {
        Some(k) => {
            if k == name {
                return true;
            }
            // also accept raw ids like "0x2a35"
            if n.key & crate::model::STRKEY == 0 {
                return name.eq_ignore_ascii_case(&format!("0x{:04x}", n.key));
            }
            false
        }
        None => false,
    }
}

fn select(doc: &Doc, cur: u32, spec: &str) -> Result<u32, String> {
    if !is_container(doc, cur) {
        return Err(format!(
            "node at this position is a leaf, not a container (segment {spec:?})"
        ));
    }
    let spec = unquote(spec);
    let has_sel = spec.ends_with(']') && spec.contains('[');
    let (name, inside) = if has_sel {
        let open = spec.find('[').unwrap();
        (&spec[..open], Some(spec[open + 1..spec.len() - 1].trim()))
    } else {
        (spec, None)
    };

    let kids = doc.kids(cur);

    // ---- bare array element: [i] ----
    if name.is_empty() {
        let idx = inside
            .as_deref()
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(|_| "array index expected".to_string())?;
        let elems: Vec<usize> = kids.clone().filter(|&i| doc.nodes[i].key == NONE).collect();
        if elems.is_empty() {
            return Err("no array elements here".into());
        }
        if idx >= elems.len() {
            return Err(format!("[{idx}] out of range ({})", elems.len()));
        }
        return Ok(elems[idx] as u32);
    }

    // ---- name#[i] : i-th occurrence of member `name` ----
    if let Some(rest) = inside.as_deref() {
        if let Some(num) = rest.strip_prefix('#') {
            let idx: usize = num
                .trim()
                .parse()
                .map_err(|_| "occurrence index expected after '#'".to_string())?;
            let occ: Vec<usize> = kids
                .clone()
                .filter(|&i| key_matches(doc, i, name))
                .collect();
            if occ.is_empty() {
                return Err(format!("key not found: {name:?}"));
            }
            if idx >= occ.len() {
                return Err(format!(
                    "{name}#[{idx}] out of range ({} occurrences)",
                    occ.len()
                ));
            }
            return Ok(occ[idx] as u32);
        }
    }

    // ---- name[tag=GER] : tag-matched record ----
    if let Some(rest) = inside.as_deref() {
        if let Some(want) = rest.strip_prefix("tag=") {
            let want = want.trim().trim_matches('"').trim_matches('\'');
            for i in kids.clone() {
                if !key_matches(doc, i, name) {
                    continue;
                }
                // direct: a child record of `name` carrying the tag
                for rec in doc.kids(i as u32).clone() {
                    if doc.nodes[rec].lex == crate::model::OPEN && has_tag(doc, rec, want) {
                        return Ok(rec as u32);
                    }
                    // one level deeper: rec's child containers carrying the tag
                    for sub in doc.kids(rec as u32).clone() {
                        if doc.nodes[sub].lex == crate::model::OPEN && has_tag(doc, sub, want) {
                            return Ok(sub as u32);
                        }
                    }
                }
            }
            return Err(format!("no entry {name}[tag={want}]"));
        }
    }

    // ---- name or name[i] ----
    let first = doc
        .kids(cur)
        .find(|&i| key_matches(doc, i, name))
        .ok_or_else(|| format!("key not found: {name:?}"))?;

    if let Some(rest) = inside.as_deref() {
        let idx: usize = rest
            .trim()
            .parse()
            .map_err(|_| "child index expected in [..]".to_string())?;
        let node = &doc.nodes[first];
        if node.lex != crate::model::OPEN {
            return Err(format!("{name} is not a container"));
        }
        let n = node.nkids as usize;
        if idx >= n {
            return Err(format!("{name}[{idx}] out of range ({n} children)"));
        }
        match doc.kids(first as u32).nth(idx) {
            Some(c) => Ok(c as u32),
            None => Err(format!("{name}[{idx}] out of range ({n} children)")),
        }
    } else {
        Ok(first as u32)
    }
}

fn has_tag(doc: &Doc, record: usize, want: &str) -> bool {
    for ch in doc.kids(record as u32) {
        if let Some(k) = doc.key_name(&doc.nodes[ch]) {
            if k == "tag" && doc.decode(ch as u32).eq_str(want) {
                return true;
            }
        }
    }
    false
}

/// Build one path segment for node `c` under `parent`, disambiguating repeated
/// keys with `name#[i]` and bare elements with `[i]`. Used by `find`, which
/// builds paths top-down during its walk (no parent reconstruction needed).
pub fn segment_for(doc: &Doc, parent: u32, c: usize) -> String {
    let n = &doc.nodes[c];
    if n.key == NONE {
        let pos = doc
            .kids(parent)
            .filter(|&i| doc.nodes[i].key == NONE)
            .position(|i| i == c)
            .unwrap_or(0);
        return format!("[{pos}]");
    }
    let name = doc.key_display(n).unwrap_or_default();
    let sibs = doc.kids(parent);
    let count = sibs.clone().filter(|&i| key_matches(doc, i, &name)).count();
    if count > 1 {
        let occ = sibs
            .filter(|&i| key_matches(doc, i, &name))
            .position(|i| i == c)
            .unwrap_or(0);
        format!("{name}#[{occ}]")
    } else {
        name
    }
}
