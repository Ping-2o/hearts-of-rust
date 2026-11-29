//! Document loading, format detection and the surgical-edit machinery.

use crate::binary;
use crate::model::{Doc, Format};
use crate::text;
use crate::tokens::Tokens;

/// Load and parse a file, auto-detecting the format:
/// * `HOI4bin` magic  -> binary save
/// * `HOI4txt` magic  -> text save
/// * anything else    -> try binary (.pr), fall back to text (mod files)
pub fn load(path: &str, tokens_path: Option<&str>) -> Result<Doc, String> {
    let data = std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let tokens = match tokens_path {
        Some(p) => {
            let s = std::fs::read_to_string(p)
                .map_err(|e| format!("cannot read token table {p}: {e}"))?;
            Tokens::parse(&s)
        }
        None => Tokens::embedded(),
    };

    let (fmt, start) = Format::sniff(&data);
    match fmt {
        Format::Text => {
            let out = text::parse(&data, start)
                .map_err(|e| format!("text parse failed: {e}"))?;
            if out.end != data.len() {
                return Err(format!(
                    "text parse stopped at 0x{:x} of 0x{:x}",
                    out.end,
                    data.len()
                ));
            }
            Ok(Doc {
                path: path.to_string(),
                data,
                nodes: out.nodes,
                strkeys: out.strkeys,
                binkeys: Vec::new(),
                fmt,
                start,
                tokens,
            })
        }
        Format::SaveBinary => {
            let out = binary::parse(&data, start)
                .map_err(|e| format!("binary save parse failed: {e}"))?;
            if out.end != data.len() {
                return Err(format!(
                    "trailing bytes after 0x{:x} of 0x{:x} (desync?)",
                    out.end,
                    data.len()
                ));
            }
            Ok(Doc {
                path: path.to_string(),
                data,
                nodes: out.nodes,
                strkeys: Vec::new(),
                binkeys: out.binkeys,
                fmt,
                start,
                tokens,
            })
        }
        Format::PrBinary => match binary::parse(&data, 0) {
            Ok(out) if out.end == data.len() => Ok(Doc {
                path: path.to_string(),
                data,
                nodes: out.nodes,
                strkeys: Vec::new(),
                binkeys: out.binkeys,
                fmt,
                start: 0,
                tokens,
            }),
            binary_err => {
                // maybe a plain Clausewitz text file (mod/game file)
                match text::parse(&data, 0) {
                    Ok(out) if out.end == data.len() => Ok(Doc {
                        path: path.to_string(),
                        data,
                        nodes: out.nodes,
                        strkeys: out.strkeys,
                        binkeys: Vec::new(),
                        fmt: Format::Text,
                        start: 0,
                        tokens,
                    }),
                    _ => Err(format!(
                        "binary parse failed: {}",
                        binary_err.err().unwrap_or_else(|| "did not consume whole file".into())
                    )),
                }
            }
        },
    }
}

/// Replace the value-token span at (off, len) with `new_bytes`, keeping every
/// other byte of the file identical.
pub fn splice(doc: &Doc, node_off: u32, node_len: u32, new_bytes: &[u8]) -> Vec<u8> {
    let s = node_off as usize;
    let e = (node_off + node_len) as usize;
    let mut out = Vec::with_capacity(doc.data.len() + new_bytes.len());
    out.extend_from_slice(&doc.data[..s]);
    out.extend_from_slice(new_bytes);
    out.extend_from_slice(&doc.data[e..]);
    out
}

/// Write `new_data` to `out_path`, backing up the existing file first
/// (unless disabled or writing to a different path).
pub fn save(
    out_path: &str,
    original_path: &str,
    new_data: &[u8],
    backup: bool,
) -> Result<u64, String> {
    if backup && out_path == original_path {
        if let Ok(orig) = std::fs::read(original_path) {
            let bak = format!("{original_path}.bak");
            std::fs::write(&bak, &orig)
                .map_err(|e| format!("cannot write backup {bak}: {e}"))?;
        }
    }
    std::fs::write(out_path, new_data).map_err(|e| format!("cannot write {out_path}: {e}"))?;
    Ok(new_data.len() as u64)
}

/// Apply an edit to the in-memory document (GUI/programmatic use).
///
/// * Fixed-width scalars are edited **in place**: only the payload bytes in
///   `data` are overwritten, so every byte span stays valid and no re-parse
///   is needed (this also preserves the F32 u16 tail).
/// * Strings / bare tokens replace the whole value token; the document is
///   re-parsed from the spliced bytes (structure-preserving, guaranteed by
///   the format's byte-exactness).
///
/// Node indices of a re-parsed document change; callers that track a
/// selection should track *paths*, not indices.
pub fn apply_edit(doc: &mut Doc, node_idx: u32, input: &str) -> Result<(), String> {
    use crate::model::{Format, OPEN};

    let node = doc.nodes[node_idx as usize];
    if node.lex == OPEN {
        return Err("cannot edit a container".into());
    }
    if let Some(vlen) = crate::model::scalar_value_size(node.lex) {
        let payload = crate::binary::encode_scalar_payload(node.lex, input)?;
        if payload.len() != vlen as usize {
            return Err("internal: payload size mismatch".into());
        }
        let off = (node.off + 2) as usize;
        let end = off + vlen as usize;
        if end > doc.data.len() {
            return Err("corrupt node span".into());
        }
        doc.data[off..end].copy_from_slice(&payload);
        return Ok(());
    }

    // whole-token replacement (strings, bare tokens, text values)
    let token = match doc.fmt {
        Format::Text => crate::text::encode_value(node.lex, input)?,
        _ => crate::binary::encode_value(&doc.tokens, node.lex, input)?,
    };
    let new_data = splice(doc, node.off, node.len, &token);
    match doc.fmt {
        Format::Text => {
            let out = crate::text::parse(&new_data, doc.start)
                .map_err(|e| format!("edit would corrupt the file: {e}"))?;
            if out.end != new_data.len() {
                return Err("edit would corrupt the file: trailing bytes".into());
            }
            doc.data = new_data;
            doc.nodes = out.nodes;
            doc.strkeys = out.strkeys;
            doc.binkeys = Vec::new();
        }
        _ => {
            let out = crate::binary::parse(&new_data, doc.start)
                .map_err(|e| format!("edit would corrupt the file: {e}"))?;
            if out.end != new_data.len() {
                return Err("edit would corrupt the file: trailing bytes".into());
            }
            doc.data = new_data;
            doc.nodes = out.nodes;
            doc.strkeys = Vec::new();
            doc.binkeys = out.binkeys;
        }
    }
    Ok(())
}
