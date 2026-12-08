//! cw-db — game-item database loader (S5, PLAN.md §5).
//!
//! Ports `CGameItemDatabase::LoadFromDirectory` and its per-file item
//! loop (decompiled: analysis/decomp/db/S5_DATABASE_LOAD_PROTOCOL.md):
//!
//! * enumerate a `common/<name>/` directory for `*.txt`
//!   — engine evidence (sub_102a0e870 walker): NO explicit sort; the
//!   list comes back in filesystem readdir order, which is
//!   alphabetical on all PDX target filesystems (APFS/HFS+/NTFS) and
//!   is what Paradox's `00_`/`01_` file numbering relies on. We sort
//!   explicitly for determinism (documented superset of de-facto
//!   behavior).
//! * parse each file with the engine-faithful text grammar
//!   (cw-parser); any parse error aborts the whole load (engine:
//!   CReader::Error)
//! * every top-level keyed member of a file's root is one item; items
//!   load in file order, and a later item with the same name
//!   overrides an earlier one (the modding override model)
//! * `@`-annotations and comments are already discarded by the parser
//!
//! Items keep their arena node and are traversed through
//! `cw_parser::reader` (the GetToken-shaped API).

pub mod mods;
pub mod vfs;

pub use mods::{ModDescriptor, ModError};
pub use vfs::GameVfs;

use cw_parser::model::{Doc, Format, NONE, OPEN};
use cw_parser::reader::Members;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for Error {}

/// Database file-shape profile. The engine has a per-database reader
/// (each instantiation knows its own shape); the profiles here encode
/// the observed shapes:
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    /// Auto-detect per file (default): single wrapper member named
    /// like the directory (`ideas = { … }`) → its children are items
    /// (engine special-case sub-loop, cf. the `ability` token 0x388b);
    /// a single other top-level container member → it IS the item;
    /// multiple top-level members → the file itself is the item.
    #[default]
    Auto,
    /// Wrapper → CATEGORY containers → items (grandchildren), e.g.
    /// `ideas = { economy = { undisturbed_isolation = { … } } }`.
    /// Category names are kept per item (`Database::category`).
    Wrapper2,
    /// Every top-level member of a file is an item (no wrapper
    /// handling at all).
    Items,
}

/// Reference to one loaded item (name + where it lives).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemRef {
    /// Index into `Database::files`.
    pub file: usize,
    /// Arena node index of the item's value (inside that file's doc).
    pub node: u32,
}

/// A loaded `common/<name>/` database.
#[derive(Default)]
pub struct Database {
    files: Vec<Doc>,
    /// (item name, ref, category) in load order.
    items: Vec<(String, ItemRef, Option<String>)>,
    /// name → latest overriding ItemRef (modding override model).
    by_name: BTreeMap<String, ItemRef>,
    /// Root-level bare array elements (rare; counted, kept per file).
    root_elements: usize,
    wrapper: String,
    shape: Shape,
}

impl Database {
    /// Engine-faithful load: `*.txt` from `dir` in sorted (=
    /// de-facto alphabetical) order; abort on any parse failure.
    pub fn load_dir(dir: &Path) -> Result<Database, Error> {
        Database::load_dir_shaped(dir, Shape::Auto)
    }

    pub fn load_dir_shaped(dir: &Path, shape: Shape) -> Result<Database, Error> {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| Error(format!("read_dir {}: {e}", dir.display())))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file() && p.extension().map(|x| x == "txt").unwrap_or(false)
            })
            .collect();
        files.sort();
        let wrapper = dir
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut src = Vec::with_capacity(files.len());
        for path in files {
            let data = std::fs::read(&path)
                .map_err(|e| Error(format!("read {}: {e}", path.display())))?;
            src.push((path, data));
        }
        Database::load_from_files(wrapper, shape, src)
    }

    /// Load a database directory through a [`GameVfs`] overlay (base
    /// game + mods). `rel_dir` is game-root-relative, e.g.
    /// `common/technologies`; the wrapper name is its last component.
    pub fn load_vfs(vfs: &GameVfs, rel_dir: &str) -> Result<Database, Error> {
        Database::load_vfs_shaped(vfs, rel_dir, Shape::Auto)
    }

    pub fn load_vfs_shaped(
        vfs: &GameVfs,
        rel_dir: &str,
        shape: Shape,
    ) -> Result<Database, Error> {
        let wrapper = rel_dir
            .rsplit('/')
            .find(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        let mut src = Vec::new();
        for (_, path) in vfs.files_in(rel_dir, "txt") {
            let data = std::fs::read(&path)
                .map_err(|e| Error(format!("read {}: {e}", path.display())))?;
            src.push((path, data));
        }
        Database::load_from_files(wrapper, shape, src)
    }

    fn load_from_files(
        wrapper: String,
        shape: Shape,
        files: Vec<(PathBuf, Vec<u8>)>,
    ) -> Result<Database, Error> {
        let mut db = Database { wrapper, shape, ..Default::default() };
        for (path, data) in files {
            let parsed = cw_parser::text::parse(&data, 0)
                .map_err(|e| Error(format!("{}: {e}", path.display())))?;
            let fi = db.files.len();
            db.files.push(Doc {
                path: path.to_string_lossy().into_owned(),
                data,
                nodes: parsed.nodes,
                strkeys: parsed.strkeys,
                binkeys: Vec::new(),
                fmt: Format::Text,
                start: 0,
                tokens: cw_tokens::Tokens::default(),
            });
            let root = 0u32;
            let mut tops: Vec<(String, u32)> = Vec::new();
            {
                let doc = &db.files[fi];
                let mut kid = doc.nodes[root as usize].kid0;
                while kid != NONE {
                    let node = doc.nodes[kid as usize];
                    if node.key != NONE {
                        if let Some(name) = doc.key_name(&node) {
                            tops.push((name, kid));
                        }
                    } else {
                        db.root_elements += 1;
                    }
                    kid = node.next;
                }
            }
            let wrapper = db.wrapper.clone();
            let single_wrapper = tops.len() == 1
                && tops[0].0 == wrapper
                && db.files[fi].nodes[tops[0].1 as usize].lex == OPEN;
            let wrap = if single_wrapper { Some(tops[0].1) } else { None };

            match shape {
                Shape::Wrapper2 => {
                    // `wrapper = { category = { item = {…} … } … }`
                    if let Some(w) = wrap {
                        let mut cat = db.files[fi].nodes[w as usize].kid0;
                        while cat != NONE {
                            let cnode = db.files[fi].nodes[cat as usize];
                            let cat_name = if cnode.key != NONE {
                                db.files[fi].key_name(&cnode)
                            } else {
                                None
                            };
                            let mut kid = cnode.kid0;
                            while kid != NONE {
                                let node = db.files[fi].nodes[kid as usize];
                                if node.key != NONE {
                                    if let Some(name) = db.files[fi].key_name(&node) {
                                        let r = ItemRef { file: fi, node: kid };
                                        db.items.push((name.clone(), r, cat_name.clone()));
                                        db.by_name.insert(name, r);
                                    }
                                }
                                kid = node.next;
                            }
                            cat = cnode.next;
                        }
                    }
                }
                Shape::Auto => {
                    if let Some(w) = wrap {
                        // `ideas = { item1 = {…} … }`
                        let mut kid = db.files[fi].nodes[w as usize].kid0;
                        while kid != NONE {
                            let node = db.files[fi].nodes[kid as usize];
                            if node.key != NONE {
                                if let Some(name) = db.files[fi].key_name(&node) {
                                    let r = ItemRef { file: fi, node: kid };
                                    db.items.push((name.clone(), r, None));
                                    db.by_name.insert(name, r);
                                }
                            }
                            kid = node.next;
                        }
                    } else if tops.len() == 1
                        && db.files[fi].nodes[tops[0].1 as usize].lex == OPEN
                    {
                        // `SINGLE_ITEM_NAME = { … }`
                        let r = ItemRef { file: fi, node: tops[0].1 };
                        db.items.push((tops[0].0.clone(), r, None));
                        db.by_name.insert(tops[0].0.clone(), r);
                    } else {
                        // the FILE is the item (e.g. common/countries/)
                        let name = path
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.to_string_lossy().into_owned());
                        let r = ItemRef { file: fi, node: root };
                        db.items.push((name.clone(), r, None));
                        db.by_name.insert(name, r);
                    }
                }
                Shape::Items => {
                    // every top-level member is an item
                    for (name, node) in tops {
                        let r = ItemRef { file: fi, node };
                        db.items.push((name.clone(), r, None));
                        db.by_name.insert(name, r);
                    }
                }
            }
        }
        Ok(db)
    }

    /// All items in load order (duplicates included — override history
    /// preserved; see `get` for the effective item).
    pub fn items(&self) -> &[(String, ItemRef, Option<String>)] {
        &self.items
    }

    /// Category of an item (Wrapper2 shape), if any.
    pub fn category(&self, r: ItemRef) -> Option<&str> {
        self.items
            .iter()
            .find(|(_, ir, _)| *ir == r)
            .and_then(|(_, _, c)| c.as_deref())
    }

    /// Effective item by name (last definition wins).
    pub fn get(&self, name: &str) -> Option<ItemRef> {
        self.by_name.get(name).copied()
    }

    /// The shape this database was loaded with.
    pub fn shape(&self) -> Shape {
        self.shape
    }

    /// Number of distinct item names.
    pub fn len(&self) -> usize {
        self.by_name.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty()
    }

    /// Item names (sorted).
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.by_name.keys().map(|s| s.as_str())
    }

    /// GetToken-shaped member iteration over an item's contents.
    pub fn members(&self, item: ItemRef) -> Members<'_> {
        self.files[item.file].members(item.node)
    }

    /// Bare array elements of an item's container value.
    pub fn elements(&self, item: ItemRef) -> Members<'_> {
        self.files[item.file].elements(item.node)
    }

    /// The document an item lives in (for byte-precise work).
    pub fn doc(&self, item: ItemRef) -> &Doc {
        &self.files[item.file]
    }

    /// Root-level bare array elements seen (engine would flag these
    /// as unknown members; we count them).
    pub fn root_elements(&self) -> usize {
        self.root_elements
    }
}
