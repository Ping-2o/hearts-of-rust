//! Tree rendering: `show`, `list`, `find`, and JSON/CSV export.

use crate::model::{Doc, Node, Val, OPEN};
use crate::path::segment_for;
use std::io::Write;

/// Render a subtree starting at node `root` (its children, if it is a
/// container; otherwise the single value).
pub fn show(doc: &Doc, root: u32, depth: usize, out: &mut impl Write) {
    let n = &doc.nodes[root as usize];
    if n.lex != OPEN {
        let _ = writeln!(out, "{}", doc.plain(root));
        return;
    }
    show_items(doc, doc.kids(root), depth, 0, out);
}

fn show_items(doc: &Doc, kids: impl Iterator<Item = usize>, depth: usize, indent: usize, out: &mut impl Write) {
    let pad = "  ".repeat(indent);
    for (pos, i) in kids.enumerate() {
        let n: &Node = &doc.nodes[i];
        let kn = doc.key_display(n).unwrap_or_else(|| format!("[{pos}]"));
        if n.lex == OPEN {
            let _ = writeln!(out, "{pad}{kn} = {{ {}}}", n.nkids);
            if indent + 1 < depth {
                show_items(doc, doc.kids(i as u32), depth, indent + 1, out);
            }
        } else {
            let _ = writeln!(out, "{pad}{kn} = {}", doc.plain(i as u32));
        }
    }
}

/// One level of children of `path` (or the root).
pub fn list(doc: &Doc, root: u32, out: &mut impl Write) {
    for (pos, i) in doc.kids(root).enumerate() {
        let n: &Node = &doc.nodes[i];
        let kn = doc.key_display(n).unwrap_or_else(|| format!("[{pos}]"));
        let v = doc.plain(i as u32);
        let _ = writeln!(out, "{kn} = {v}");
    }
}

/// Case-insensitive substring search over key names. Prints `path = value`
/// for every match, building resolvable paths as it walks.
pub fn find(doc: &Doc, query: &str, limit: usize, out: &mut impl Write) -> std::io::Result<usize> {
    let q = query.to_ascii_lowercase();
    let mut found = 0usize;
    let mut total = 0usize;
    walk_find(doc, 0, "", &q, limit, &mut found, &mut total, out)?;
    Ok(total)
}

/// Same search, but collects `(path, value)` results instead of printing
/// (used by the GUI).
pub fn find_collect(doc: &Doc, query: &str, limit: usize) -> Vec<(String, String)> {
    let q = query.to_ascii_lowercase();
    let mut out = Vec::new();
    collect_find(doc, 0, "", &q, limit, &mut out);
    out
}

fn collect_find(
    doc: &Doc,
    parent: u32,
    prefix: &str,
    q: &str,
    limit: usize,
    out: &mut Vec<(String, String)>,
) {
    if out.len() >= limit {
        return;
    }
    for i in doc.kids(parent) {
        let n: &Node = &doc.nodes[i];
        let seg = segment_for(doc, parent, i);
        let full = if prefix.is_empty() {
            seg
        } else {
            format!("{prefix}.{seg}")
        };
        if let Some(name) = doc.key_display(n) {
            if name.to_ascii_lowercase().contains(q) {
                out.push((full.clone(), doc.plain(i as u32)));
                if out.len() >= limit {
                    return;
                }
            }
        }
        if n.lex == OPEN {
            collect_find(doc, i as u32, &full, q, limit, out);
        }
    }
}

fn walk_find(
    doc: &Doc,
    parent: u32,
    prefix: &str,
    q: &str,
    limit: usize,
    found: &mut usize,
    total: &mut usize,
    out: &mut impl Write,
) -> std::io::Result<()> {
    for i in doc.kids(parent) {
        let n: &Node = &doc.nodes[i];
        let seg = segment_for(doc, parent, i);
        let full = if prefix.is_empty() {
            seg.clone()
        } else {
            format!("{prefix}.{seg}")
        };
        if let Some(name) = doc.key_display(n) {
            if name.to_ascii_lowercase().contains(q) {
                *total += 1;
                if *found < limit {
                    writeln!(out, "{full} = {}", doc.plain(i as u32))?;
                    *found += 1;
                }
            }
        }
        if n.lex == OPEN {
            walk_find(doc, i as u32, &full, q, limit, found, total, out)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------
pub fn to_json(doc: &Doc, root: u32, depth: usize) -> serde_json::Value {
    conv(doc, root as usize, depth)
}

fn conv(doc: &Doc, i: usize, depth: usize) -> serde_json::Value {
    let n = &doc.nodes[i];
    let key = doc.key_display(n);
    let key = serde_json::Value::String(key.unwrap_or_default());
    if n.lex == OPEN {
        if depth == 0 {
            return serde_json::json!({
                "key": key, "type": "container", "items": serde_json::Value::Null,
            });
        }
        let items: Vec<serde_json::Value> =
            doc.kids(i as u32).map(|c| conv(doc, c, depth - 1)).collect();
        return serde_json::json!({
            "key": key, "type": "container", "items": items,
        });
    }
    match doc.decode(i as u32) {
        Val::Container(_) => unreachable!(),
        Val::Bool(v) => serde_json::json!({"key": key, "type": doc.type_tag(i as u32), "value": v}),
        Val::I32(v) => serde_json::json!({"key": key, "type": doc.type_tag(i as u32), "value": v}),
        Val::U32(v) => serde_json::json!({"key": key, "type": doc.type_tag(i as u32), "value": v}),
        Val::I64(v) => serde_json::json!({"key": key, "type": doc.type_tag(i as u32), "value": v}),
        Val::U64(v) => serde_json::json!({"key": key, "type": doc.type_tag(i as u32), "value": v.to_string()}),
        Val::F32(v) | Val::F64(v) => serde_json::json!({"key": key, "type": doc.type_tag(i as u32), "value": v}),
        Val::Str(v) | Val::Bare(v) => serde_json::json!({"key": key, "type": doc.type_tag(i as u32), "value": v}),
        Val::Token(id) => serde_json::json!({
            "key": key, "type": "TOKEN",
            "value": doc.tokens.name_or_hex(id),
        }),
    }
}

/// Flatten to csv rows of (path, type, value).
pub fn to_csv(doc: &Doc, root: u32, max_depth: usize) -> Vec<(String, String, String)> {
    let mut rows = Vec::new();
    walk_csv(doc, root, "", 0, max_depth, &mut rows);
    rows
}

fn walk_csv(
    doc: &Doc,
    parent: u32,
    path: &str,
    depth: usize,
    max_depth: usize,
    rows: &mut Vec<(String, String, String)>,
) {
    for i in doc.kids(parent) {
        let n: &Node = &doc.nodes[i];
        let seg = segment_for(doc, parent, i);
        let cp = if path.is_empty() {
            seg
        } else if seg.starts_with('[') {
            format!("{path}{seg}")
        } else {
            format!("{path}.{seg}")
        };
        if n.lex == OPEN {
            if depth + 1 <= max_depth {
                walk_csv(doc, i as u32, &cp, depth + 1, max_depth, rows);
            }
        } else {
            rows.push((cp, doc.type_tag(i as u32).to_string(), doc.plain(i as u32)));
        }
    }
}

/// Node count helper for `verify`/stats output.
pub fn count_nodes(doc: &Doc) -> usize {
    doc.nodes.len() - 1
}

/// Count containers (useful sanity metric).
pub fn count_containers(doc: &Doc) -> usize {
    doc.nodes.iter().filter(|n| n.lex == OPEN).count()
}
