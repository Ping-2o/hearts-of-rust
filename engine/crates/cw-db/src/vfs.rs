//! Overlay virtual filesystem for the base game + mods.
//!
//! Load order is the engine's: the base game first, then mods in
//! dependency order (a mod's `dependencies` must load before it; ties
//! keep insertion order). Later layers override earlier ones by
//! relative path, and a mod's `replace_path` hides everything under
//! that directory from every earlier layer.
//!
//! Paths are relative to the game root, `/`-separated, e.g.
//! `common/technologies/artillery.txt`. The VFS never reads outside the
//! layered roots (`..` components are collapsed by
//! [`normalize_rel`](crate::mods::normalize_rel)).

use crate::mods::{discover, normalize_rel, ModDescriptor, ModError};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
struct Layer {
    root: PathBuf,
    descriptor: Option<ModDescriptor>,
}

/// Base game + mod overlay.
#[derive(Clone, Debug)]
pub struct GameVfs {
    base: PathBuf,
    /// mods in load order (base game is implicit layer 0).
    mods: Vec<ModDescriptor>,
}

impl GameVfs {
    /// A VFS over the base game installation at `base_game` (the
    /// directory that contains `common/`, `history/`, `interface/`, …).
    pub fn new(base_game: &Path) -> Self {
        GameVfs { base: base_game.to_path_buf(), mods: Vec::new() }
    }

    pub fn base(&self) -> &Path {
        &self.base
    }

    /// Add one mod: a `.mod` file, a mod directory (with
    /// `descriptor.mod`), or a folder of `.mod` files. Returns the
    /// number of descriptors added.
    ///
    /// A descriptor whose `path` does not exist is still accepted (the
    /// launcher may list disabled/removed mods); it simply contributes
    /// no files.
    pub fn add_mod(&mut self, path: &Path) -> Result<usize, ModError> {
        let found = discover(path)?;
        let n = found.len();
        self.mods.extend(found);
        self.reorder();
        Ok(n)
    }

    /// Add every mod in `paths`, stopping at the first error.
    pub fn add_mods<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a Path>,
    ) -> Result<usize, ModError> {
        let mut total = 0;
        for p in paths {
            total += self.add_mod(p)?;
        }
        Ok(total)
    }

    /// Descriptors in effective load order.
    pub fn mods(&self) -> &[ModDescriptor] {
        &self.mods
    }

    /// Stable topological reorder: if A depends on B (by name), B loads
    /// before A. Unknown dependencies and cycles keep insertion order.
    fn reorder(&mut self) {
        let n = self.mods.len();
        if n < 2 {
            return;
        }
        let mut done = vec![false; n];
        let mut order = Vec::with_capacity(n);
        // DFS post-order with a visiting set to break cycles.
        fn visit(
            i: usize,
            mods: &[ModDescriptor],
            done: &mut [bool],
            stack: &mut [bool],
            order: &mut Vec<usize>,
        ) {
            if done[i] || stack[i] {
                return;
            }
            stack[i] = true;
            for dep in &mods[i].dependencies {
                if let Some(j) = mods.iter().position(|m| &m.name == dep) {
                    visit(j, mods, done, stack, order);
                }
            }
            stack[i] = false;
            done[i] = true;
            order.push(i);
        }
        let mut stack = vec![false; n];
        for i in 0..n {
            visit(i, &self.mods, &mut done, &mut stack, &mut order);
        }
        let old = std::mem::take(&mut self.mods);
        let mut slots: Vec<Option<ModDescriptor>> = old.into_iter().map(Some).collect();
        self.mods = order.into_iter().map(|i| slots[i].take().unwrap()).collect();
    }

    fn layers(&self) -> impl Iterator<Item = Layer> + '_ {
        std::iter::once(Layer { root: self.base.clone(), descriptor: None }).chain(
            self.mods.iter().map(|m| Layer { root: m.root.clone(), descriptor: Some(m.clone()) }),
        )
    }

    /// Resolve a relative game path through the overlay.
    pub fn resolve(&self, rel: &str) -> Option<PathBuf> {
        let rel = normalize_rel(rel);
        if rel.is_empty() {
            return None;
        }
        let mut found: Option<PathBuf> = None;
        for layer in self.layers() {
            if let Some(d) = &layer.descriptor {
                if d.replaces(&rel) {
                    found = None; // replace_path hides earlier layers
                }
            }
            let p = layer.root.join(&rel);
            if p.is_file() {
                found = Some(p);
            }
        }
        found
    }

    /// Read a file through the overlay.
    pub fn read(&self, rel: &str) -> Option<Vec<u8>> {
        let p = self.resolve(rel)?;
        std::fs::read(p).ok()
    }

    /// Entry names (files and directories) directly under `rel_dir`,
    /// sorted. Overlay semantics apply (replace_path clears earlier
    /// entries).
    pub fn list(&self, rel_dir: &str) -> Vec<String> {
        let rd = normalize_rel(rel_dir);
        let prefix = if rd.is_empty() { String::new() } else { format!("{rd}/") };
        self.collect(&rd, false, None)
            .into_keys()
            .map(|k| k.strip_prefix(&prefix).unwrap_or(&k).to_string())
            .collect()
    }

    /// Files directly under `rel_dir` with extension `ext` (no leading
    /// dot; empty = any), as `(relative path, absolute path)` sorted by
    /// relative path.
    pub fn files_in(&self, rel_dir: &str, ext: &str) -> Vec<(String, PathBuf)> {
        self.collect(rel_dir, false, Some(ext)).into_iter().collect()
    }

    /// Every file under `rel_dir` (recursively) with extension `ext`,
    /// as `(relative path, absolute path)` sorted by relative path.
    pub fn iter_files(&self, rel_dir: &str, ext: &str) -> Vec<(String, PathBuf)> {
        self.collect(rel_dir, true, Some(ext)).into_iter().collect()
    }

    /// The overlay collection: start empty, and for each layer in load
    /// order first drop everything under its `replace_path`s, then add
    /// its own entries (overwriting earlier ones).
    fn collect(
        &self,
        rel_dir: &str,
        recursive: bool,
        ext: Option<&str>,
    ) -> BTreeMap<String, PathBuf> {
        let rel_dir = normalize_rel(rel_dir);
        let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();
        for layer in self.layers() {
            if let Some(d) = &layer.descriptor {
                for rp in &d.replace_paths {
                    out.retain(|k, _| k != rp && !k.starts_with(&format!("{rp}/")));
                }
            }
            let dir = layer.root.join(&rel_dir);
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                let Some(name) = p.file_name().map(|s| s.to_string_lossy().into_owned()) else {
                    continue;
                };
                let rel = if rel_dir.is_empty() { name.clone() } else { format!("{rel_dir}/{name}") };
                if p.is_dir() {
                    if recursive {
                        for (k, v) in self.collect_layer_dir(&layer, &p, &rel, ext) {
                            out.insert(k, v);
                        }
                    }
                    // directories themselves are listed by `list`
                    if ext.is_none() && !recursive {
                        out.insert(rel, p);
                    }
                } else if p.is_file() && matches_ext(&p, ext) {
                    out.insert(rel, p);
                }
            }
        }
        out
    }

    /// Recursive descent inside one layer (replace semantics are applied
    /// by the caller per layer, so this only adds files).
    fn collect_layer_dir(
        &self,
        _layer: &Layer,
        dir: &Path,
        rel: &str,
        ext: Option<&str>,
    ) -> BTreeMap<String, PathBuf> {
        let mut out = BTreeMap::new();
        let Ok(rd) = std::fs::read_dir(dir) else { return out };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let Some(name) = p.file_name().map(|s| s.to_string_lossy().into_owned()) else {
                continue;
            };
            let r = format!("{rel}/{name}");
            if p.is_dir() {
                out.extend(self.collect_layer_dir(_layer, &p, &r, ext));
            } else if p.is_file() && matches_ext(&p, ext) {
                out.insert(r, p);
            }
        }
        out
    }
}

fn matches_ext(p: &Path, ext: Option<&str>) -> bool {
    match ext {
        None | Some("") => true,
        Some(e) => p
            .extension()
            .map(|x| x.eq_ignore_ascii_case(e))
            .unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!(
                "cwdb_vfs_{}_{}_{}",
                std::process::id(),
                name,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn file(&self, rel: &str, content: &str) -> PathBuf {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, content).unwrap();
            p
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read(vfs: &GameVfs, rel: &str) -> Option<String> {
        vfs.read(rel).map(|b| String::from_utf8(b).unwrap())
    }

    const MOD_A: &str = r#"
name="Mod A"
path="{ROOT}/a"
supported_version="1.19.*"
replace_path="common/technologies"
tags={ "Gameplay" }
"#;
    const MOD_B: &str = r#"
name="Mod B"
path="{ROOT}/b"
dependencies={ "Mod A" }
"#;

    fn mod_file(t: &Tmp, dir: &str, root: &str, body: &str) {
        let body = body.replace("{ROOT}", &t.path().to_string_lossy());
        t.file(&format!("{dir}/{root}.mod"), &body);
    }

    #[test]
    fn normalize_relative_paths() {
        assert_eq!(normalize_rel("common\\technologies\\"), "common/technologies");
        assert_eq!(normalize_rel("/common//tech/./x/"), "common/tech/x");
        assert_eq!(normalize_rel("a/b/../c"), "a/c");
        assert_eq!(normalize_rel(""), "");
    }

    #[test]
    fn descriptor_fields_parse() {
        let t = Tmp::new("desc");
        let p = t.file(
            "m.mod",
            r#"
name="My Mod"
path="mods/my"
supported_version="1.19.*"
version="0.5.0"
remote_file_id="12345"
picture="thumbnail.png"
tags={ "Gameplay" "Utilities" }
dependencies={ "Base Mod" "Other" }
replace_path="common/technologies"
replace_path="history/countries/"
"#,
        );
        let d = ModDescriptor::from_file(&p).unwrap();
        assert_eq!(d.name, "My Mod");
        assert_eq!(d.root, t.path().join("mods/my"));
        assert_eq!(d.raw_path.as_deref(), Some("mods/my"));
        assert_eq!(d.supported_version.as_deref(), Some("1.19.*"));
        assert_eq!(d.version.as_deref(), Some("0.5.0"));
        assert_eq!(d.remote_file_id.as_deref(), Some("12345"));
        assert_eq!(d.tags, vec!["Gameplay", "Utilities"]);
        assert_eq!(d.dependencies, vec!["Base Mod", "Other"]);
        assert_eq!(d.replace_paths, vec!["common/technologies", "history/countries"]);
        assert!(d.replaces("common/technologies/artillery.txt"));
        assert!(d.replaces("history/countries/GER.txt"));
        assert!(!d.replaces("common/ideas/x.txt"));
    }

    #[test]
    fn descriptor_without_path_uses_its_directory() {
        let t = Tmp::new("nopath");
        let p = t.file("mod_x/descriptor.mod", "name=\"X\"\nsupported_version=\"1.19.*\"\n");
        let d = ModDescriptor::from_file(&p).unwrap();
        assert_eq!(d.root, t.path().join("mod_x"));
        assert_eq!(d.raw_path, None);
    }

    #[test]
    fn overlay_precedence_later_mod_wins() {
        let t = Tmp::new("overlay");
        t.file("base/common/x.txt", "base");
        t.file("base/common/only_base.txt", "base");
        mod_file(&t, "mods", "a", MOD_A);
        mod_file(&t, "mods", "b", MOD_B);
        t.file("a/common/x.txt", "mod-a");
        t.file("b/common/x.txt", "mod-b");

        let mut vfs = GameVfs::new(t.path().join("base").as_path());
        assert_eq!(read(&vfs, "common/x.txt").as_deref(), Some("base"));
        vfs.add_mod(&t.path().join("mods/a.mod")).unwrap();
        assert_eq!(read(&vfs, "common/x.txt").as_deref(), Some("mod-a"));
        vfs.add_mod(&t.path().join("mods/b.mod")).unwrap();
        assert_eq!(read(&vfs, "common/x.txt").as_deref(), Some("mod-b"));
        // untouched base file still visible
        assert_eq!(read(&vfs, "common/only_base.txt").as_deref(), Some("base"));
    }

    #[test]
    fn replace_path_hides_base_directory() {
        let t = Tmp::new("replace");
        t.file("base/common/technologies/aa.txt", "base-aa");
        t.file("base/common/technologies/old.txt", "base-old");
        t.file("base/common/ideas/keep.txt", "base-keep");
        mod_file(&t, "mods", "a", MOD_A);
        t.file("a/common/technologies/aa.txt", "mod-aa");
        // mod replaces the directory but does not provide old.txt
        let mut vfs = GameVfs::new(&t.path().join("base"));
        vfs.add_mod(&t.path().join("mods/a.mod")).unwrap();
        assert_eq!(read(&vfs, "common/technologies/aa.txt").as_deref(), Some("mod-aa"));
        assert_eq!(read(&vfs, "common/technologies/old.txt"), None);
        assert_eq!(read(&vfs, "common/ideas/keep.txt").as_deref(), Some("base-keep"));
        // listing the replaced dir only shows the mod's files
        let names = vfs.list("common/technologies");
        assert_eq!(names, vec!["aa.txt".to_string()]);
        // listing the parent still sees the un-replaced sibling
        let parent = vfs.list("common");
        assert!(parent.contains(&"ideas".to_string()));
        assert!(parent.contains(&"technologies".to_string()));
    }

    #[test]
    fn dependency_order_loads_dependency_first() {
        let t = Tmp::new("deps");
        t.file("base/common/x.txt", "base");
        mod_file(&t, "mods", "a", MOD_A);
        mod_file(&t, "mods", "b", MOD_B);
        t.file("a/common/x.txt", "a");
        t.file("b/common/x.txt", "b");

        // add the dependent B first: reorder must put A before B, so B wins
        let mut vfs = GameVfs::new(&t.path().join("base"));
        vfs.add_mod(&t.path().join("mods/b.mod")).unwrap();
        vfs.add_mod(&t.path().join("mods/a.mod")).unwrap();
        let names: Vec<_> = vfs.mods().iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Mod A", "Mod B"]);
        assert_eq!(read(&vfs, "common/x.txt").as_deref(), Some("b"));
    }

    #[test]
    fn missing_mod_path_contributes_nothing() {
        let t = Tmp::new("missing");
        t.file("base/common/x.txt", "base");
        t.file(
            "mods/gone.mod",
            "name=\"Gone\"\npath=\"does/not/exist\"\n",
        );
        let mut vfs = GameVfs::new(&t.path().join("base"));
        assert_eq!(vfs.add_mod(&t.path().join("mods/gone.mod")).unwrap(), 1);
        assert_eq!(read(&vfs, "common/x.txt").as_deref(), Some("base"));
        assert_eq!(vfs.list("common"), vec!["x.txt".to_string()]);
        // adding a path that is neither a .mod nor a directory errors
        assert!(vfs.add_mod(&t.path().join("nope")).is_err());
    }

    #[test]
    fn add_mod_directory_scans_mod_files() {
        let t = Tmp::new("scan");
        t.file("base/common/x.txt", "base");
        mod_file(&t, "mods", "a", MOD_A);
        mod_file(&t, "mods", "b", MOD_B);
        // moddir with descriptor.mod takes precedence over sibling .mod files
        t.file("single/descriptor.mod", "name=\"Single\"\n");
        let mut vfs = GameVfs::new(&t.path().join("base"));
        assert_eq!(vfs.add_mod(&t.path().join("mods")).unwrap(), 2);
        assert_eq!(vfs.mods().len(), 2);
        assert_eq!(vfs.add_mod(&t.path().join("single")).unwrap(), 1);
        assert_eq!(vfs.mods().last().unwrap().name, "Single");
    }

    #[test]
    fn database_loads_through_vfs_with_mod_override() {
        let t = Tmp::new("db");
        t.file(
            "base/common/ideas/00_ideas.txt",
            "ideas = { base_idea = { cost = 1 } shared = { cost = 1 } }\n",
        );
        mod_file(&t, "mods", "r", "name=\"R\"\npath=\"{ROOT}/r\"\nreplace_path=\"common/ideas\"\n");
        t.file(
            "r/common/ideas/00_ideas.txt",
            "ideas = { shared = { cost = 9 } mod_idea = { cost = 3 } }\n",
        );
        let mut vfs = GameVfs::new(&t.path().join("base"));
        // without the mod: both base ideas
        let db = crate::Database::load_vfs(&vfs, "common/ideas").unwrap();
        assert!(db.get("base_idea").is_some());
        assert_eq!(idea_cost(&db, "shared"), Some("1".to_string()));

        vfs.add_mod(&t.path().join("mods/r.mod")).unwrap();
        let db = crate::Database::load_vfs(&vfs, "common/ideas").unwrap();
        // replace_path hid the base directory entirely
        assert!(db.get("base_idea").is_none());
        assert!(db.get("mod_idea").is_some());
        assert_eq!(idea_cost(&db, "shared"), Some("9".to_string()));
    }

    fn idea_cost(db: &crate::Database, name: &str) -> Option<String> {
        let r = db.get(name)?;
        db.members(r)
            .find(|m| m.key.as_deref() == Some("cost"))
            .map(|m| db.doc(r).plain(m.idx))
    }

    /// Real launcher mod folder, when present: every descriptor parses
    /// and the overlay accepts it. Read-only.
    #[test]
    fn real_launcher_mod_folder_parses() {
        let Some(home) = std::env::var_os("HOME") else { return };
        let moddir = PathBuf::from(home)
            .join("Documents/Paradox Interactive/Hearts of Iron IV/mod");
        if !moddir.is_dir() {
            eprintln!("no launcher mod folder: skipping");
            return;
        }
        let mut vfs = GameVfs::new(Path::new("."));
        let n = vfs.add_mod(&moddir).expect("launcher mod folder loads");
        assert!(n > 0, "expected at least one .mod descriptor");
        for m in vfs.mods() {
            assert!(!m.name.is_empty(), "{}: empty name", m.descriptor_path.display());
            assert!(
                m.supported_version.is_some(),
                "{}: missing supported_version",
                m.descriptor_path.display()
            );
        }
        eprintln!("launcher mods: {:?}", vfs.mods().iter().map(|m| &m.name).collect::<Vec<_>>());
    }

    #[test]
    fn iter_files_recursive_and_filtered() {
        let t = Tmp::new("iter");
        t.file("base/common/a/x.txt", "x");
        t.file("base/common/a/sub/y.txt", "y");
        t.file("base/common/a/sub/z.json", "z");
        t.file("base/common/b/w.txt", "w");
        let vfs = GameVfs::new(&t.path().join("base"));
        let all: Vec<_> = vfs
            .iter_files("common", "txt")
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        assert_eq!(
            all,
            vec!["common/a/sub/y.txt", "common/a/x.txt", "common/b/w.txt"]
        );
        let flat: Vec<_> = vfs
            .files_in("common/a", "txt")
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        assert_eq!(flat, vec!["common/a/x.txt"]);
    }
}
