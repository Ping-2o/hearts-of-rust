//! Mod descriptors (`.mod` / `descriptor.mod`) for the virtual game
//! filesystem.
//!
//! Format (shipped launcher files + real user mods):
//!
//! ```text
//! name="Toolpack without the Errors"
//! path="/abs/or/relative/mod/root"
//! supported_version="1.17.*"
//! version="1"
//! remote_file_id="2913150560"
//! picture="thumbnail.png"
//! tags={ "Utilities" "Fixes" }
//! dependencies={ "Magna Europa: Reloaded" "Red Dusk" }
//! replace_path="common/technologies"
//! replace_path="history/countries/"
//! ```
//!
//! `path` is optional in a mod's own `descriptor.mod` (the mod root is
//! then the descriptor's directory). `replace_path` is usually
//! repeated; a container form (`replace_path = { "a" "b" }`) is also
//! accepted. Relative `path` values resolve against the descriptor's
//! directory (the launcher writes them relative to the user data dir,
//! which is where `.mod` files live).

use cw_parser::model::{Doc, Format, NONE};
use std::path::{Path, PathBuf};

/// One parsed mod descriptor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModDescriptor {
    /// Human-readable mod name (`name`).
    pub name: String,
    /// Mod root (`path`), resolved absolute when the descriptor gave
    /// one; otherwise the descriptor's directory.
    pub root: PathBuf,
    /// Raw `path` value as written (for diagnostics).
    pub raw_path: Option<String>,
    pub version: Option<String>,
    pub supported_version: Option<String>,
    pub remote_file_id: Option<String>,
    pub picture: Option<String>,
    pub tags: Vec<String>,
    /// Mod names this mod expects to load before it.
    pub dependencies: Vec<String>,
    /// Directories this mod replaces wholesale (normalized relative
    /// paths, `/` separators, no trailing slash).
    pub replace_paths: Vec<String>,
    /// The descriptor file this came from.
    pub descriptor_path: PathBuf,
}

impl ModDescriptor {
    /// Parse a `.mod` / `descriptor.mod` file.
    pub fn from_file(path: &Path) -> Result<ModDescriptor, ModError> {
        let data = std::fs::read(path)
            .map_err(|e| ModError::Io(format!("read {}: {e}", path.display())))?;
        Self::from_bytes(path, &data)
    }

    /// Parse descriptor bytes. `path` names the descriptor file (used
    /// for the default root and diagnostics).
    pub fn from_bytes(path: &Path, data: &[u8]) -> Result<ModDescriptor, ModError> {
        let parsed = cw_parser::text::parse(data, 0)
            .map_err(|e| ModError::Parse(format!("{}: {e}", path.display())))?;
        let doc = Doc {
            path: path.to_string_lossy().into_owned(),
            data: data.to_vec(),
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: Format::Text,
            start: 0,
            tokens: cw_tokens::Tokens::default(),
        };
        let dir = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        let mut d = ModDescriptor {
            root: dir.clone(),
            descriptor_path: path.to_path_buf(),
            ..Default::default()
        };
        for m in doc.members_ro(doc.root()) {
            let Some(k) = m.key else { continue };
            match k {
                "name" => d.name = doc.val_str(m.idx).unwrap_or_default().to_string(),
                "path" => {
                    if let Some(s) = doc.val_str(m.idx) {
                        d.raw_path = Some(s.to_string());
                        let p = Path::new(s);
                        d.root = if p.is_absolute() { p.to_path_buf() } else { dir.join(p) };
                    }
                }
                "version" => d.version = doc.val_str(m.idx).map(str::to_string),
                "supported_version" => {
                    d.supported_version = doc.val_str(m.idx).map(str::to_string)
                }
                "remote_file_id" => d.remote_file_id = doc.val_str(m.idx).map(str::to_string),
                "picture" => d.picture = doc.val_str(m.idx).map(str::to_string),
                "tags" => d.tags = string_list(&doc, m.idx),
                "dependencies" => d.dependencies = string_list(&doc, m.idx),
                "replace_path" => {
                    if doc.is_container(m.idx) {
                        for e in doc.elements(m.idx) {
                            if let Some(s) = doc.val_str(e.idx) {
                                d.replace_paths.push(normalize_rel(s));
                            }
                        }
                    } else if let Some(s) = doc.val_str(m.idx) {
                        d.replace_paths.push(normalize_rel(s));
                    }
                }
                _ => {}
            }
        }
        if d.name.is_empty() {
            d.name = d
                .descriptor_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        d.replace_paths.retain(|p| !p.is_empty());
        d.replace_paths.sort();
        d.replace_paths.dedup();
        Ok(d)
    }

    /// True when this mod replaces `rel` (the path itself or anything
    /// inside it).
    pub fn replaces(&self, rel: &str) -> bool {
        self.replace_paths
            .iter()
            .any(|rp| rel == rp || rel.starts_with(&format!("{rp}/")))
    }

    /// True when this mod's `replace_path` overlaps the directory
    /// `rel_dir` in either direction (used when listing a parent
    /// directory that contains a replaced subdirectory).
    pub fn replaces_overlapping(&self, rel_dir: &str) -> bool {
        self.replace_paths.iter().any(|rp| {
            rp == rel_dir
                || rp.starts_with(&format!("{rel_dir}/"))
                || rel_dir.starts_with(&format!("{rp}/"))
                || rel_dir.is_empty()
        })
    }
}

fn string_list(doc: &Doc, idx: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut kid = doc.nodes[idx as usize].kid0;
    while kid != NONE {
        let n = doc.nodes[kid as usize];
        if let Some(s) = doc.val_str(kid) {
            out.push(s.to_string());
        } else if n.key != NONE {
            if let Some(k) = doc.key_name(&n) {
                out.push(k);
            }
        }
        kid = n.next;
    }
    out
}

/// Normalize a relative game path: `/` separators, no leading `/`, no
/// `.`/`..`/empty components, no trailing slash.
pub fn normalize_rel(rel: &str) -> String {
    let mut parts = Vec::new();
    let normalized = rel.replace('\\', "/");
    for comp in normalized.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    parts.join("/")
}

/// Errors from mod discovery.
#[derive(Debug)]
pub enum ModError {
    Io(String),
    Parse(String),
    NotFound(String),
}

impl std::fmt::Display for ModError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModError::Io(s) | ModError::Parse(s) | ModError::NotFound(s) => write!(f, "{s}"),
        }
    }
}
impl std::error::Error for ModError {}

/// Discover descriptors at `path`:
/// * a `.mod` file → that descriptor;
/// * a directory containing `descriptor.mod` → that one;
/// * any other directory → every `*.mod` directly inside it.
pub fn discover(path: &Path) -> Result<Vec<ModDescriptor>, ModError> {
    if path.is_file() {
        return Ok(vec![ModDescriptor::from_file(path)?]);
    }
    if path.is_dir() {
        let local = path.join("descriptor.mod");
        if local.is_file() {
            return Ok(vec![ModDescriptor::from_file(&local)?]);
        }
        let mut mods = Vec::new();
        let rd = std::fs::read_dir(path)
            .map_err(|e| ModError::Io(format!("read_dir {}: {e}", path.display())))?;
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() && p.extension().map(|x| x == "mod").unwrap_or(false) {
                mods.push(ModDescriptor::from_file(&p)?);
            }
        }
        mods.sort_by(|a, b| a.descriptor_path.cmp(&b.descriptor_path));
        return Ok(mods);
    }
    Err(ModError::NotFound(format!(
        "no .mod descriptor or directory at {}",
        path.display()
    )))
}
