//! The binary **pdxasset** format — the container behind the game's
//! `.mesh` 3D models (409 shipped files).
//!
//! Evidence (BN decompiles, 2026-11-15 session):
//! * `sub_1029d8990` = PdxAssetDocument::Load (pdxasset.cpp:0x186):
//!   content starting with the marker `40 40 62 40` (string at
//!   0x1030e3dd7, the global `data_10341dc30`) parses as the
//!   BINARY form; anything else = the text form.
//! * `sub_1029d9570` = the binary member parser (raw-asm-verified):
//!   `'!' [namelen u8][name][tag u8 's'|'i'|'f'][count u32][payload]`
//!   — i: count×i32, f: count×f32, s: count×[strlen u32][bytes];
//!   consumed = 1 + namelen + 1 + 4 + payload. Members attach to
//!   the DEEPEST object in the last-child chain.
//! * `'['×N + name + '\0'` = descend (N-1) last-children from the
//!   root, then push a named child (sub_1029d7490, max name 64).
//! * The semantic mesh reader = `sub_1026f2ea0`
//!   (pdxmeshtype.cpp:0xa1): root objects named `object` → shape
//!   children → `mesh` children reading `p` (REQUIRED; verts =
//!   count/3), `n` (=3×verts), `ta` (=4×verts), `u0..u3`
//!   (=2×verts) with the engine's own count-mismatch errors;
//!   missing file → fallback `gfx/models/test_object.mesh`;
//!   skeleton max 50 joints.

use std::path::Path;

/// One member: a typed value array (tag 'f' | 'i' | 's').
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    F(Vec<f32>),
    I(Vec<i32>),
    S(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct Member {
    pub name: String,
    pub value: Value,
}

#[derive(Debug, Clone, Default)]
pub struct AssetObj {
    pub name: String,
    pub members: Vec<Member>,
    pub children: Vec<AssetObj>,
}

impl AssetObj {
    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.name == name)
    }
    pub fn floats(&self, name: &str) -> Option<&[f32]> {
        match self.member(name).map(|m| &m.value) {
            Some(Value::F(v)) => Some(v),
            _ => None,
        }
    }
    pub fn ints(&self, name: &str) -> Option<&[i32]> {
        match self.member(name).map(|m| &m.value) {
            Some(Value::I(v)) => Some(v),
            _ => None,
        }
    }
    pub fn string(&self, name: &str) -> Option<&str> {
        match self.member(name).map(|m| &m.value) {
            Some(Value::S(v)) => v
                .first()
                .map(|s| s.trim_end_matches('\0').as_ref()),
            _ => None,
        }
    }
    pub fn child(&self, name: &str) -> Option<&AssetObj> {
        self.children.iter().find(|c| c.name == name)
    }
    /// The engine's attach target: the deepest last-child.
    fn deepest_mut(&mut self) -> &mut AssetObj {
        let mut o = self;
        while !o.children.is_empty() {
            o = o.children.last_mut().unwrap();
        }
        o
    }
}

#[derive(Debug, Clone)]
enum Tok {
    Bare(String),
    Str(String),
}

#[derive(Debug, Clone, Default)]
pub struct PdxAssetDoc {
    pub root: AssetObj,
}

pub const BINARY_MARKER: [u8; 4] = [0x40, 0x40, 0x62, 0x40];

impl PdxAssetDoc {
    /// Parse either form (the engine sniffs by the marker):
    /// `40 40 62 40` = binary, otherwise the TEXT form.
    pub fn parse_any(bytes: &[u8]) -> Result<PdxAssetDoc, String> {
        if bytes.len() >= 4 && bytes[..4] == BINARY_MARKER {
            Self::parse(bytes)
        } else {
            Self::parse_text(bytes)
        }
    }

    /// The TEXT form (sub_1029d8990's text branch + sub_1029d8e80):
    /// `name tag count values…` members (s values are "quoted",
    /// with \" \\ \n unescaping), `[object]` / `[[name]]` bracket
    /// headers (depth = bracket count), `#` comments to EOL.
    /// Ships in real data (anim_blend_test_char.mesh).
    pub fn parse_text(bytes: &[u8]) -> Result<PdxAssetDoc, String> {
        let text = String::from_utf8_lossy(bytes);
        let mut doc = PdxAssetDoc::default();
        // tokenize: whitespace-separated, but quoted strings stay
        // one token; '#' starts a comment to EOL
        let mut tokens: Vec<Tok> = Vec::new();
        let mut chars = text.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            match c {
                ' ' | '\t' | '\r' | '\n' => {}
                '#' => {
                    for (_, c2) in chars.by_ref() {
                        if c2 == '\n' {
                            break;
                        }
                    }
                }
                '"' => {
                    let mut s = String::new();
                    let mut closed = false;
                    while let Some((_, c2)) = chars.next() {
                        if c2 == '\\' {
                            if let Some((_, c3)) = chars.next() {
                                s.push(match c3 {
                                    'n' => '\n',
                                    't' => '\t',
                                    other => other,
                                });
                            }
                        } else if c2 == '"' {
                            closed = true;
                            break;
                        } else {
                            s.push(c2);
                        }
                    }
                    if !closed {
                        return Err(format!("unterminated string at byte {i}"));
                    }
                    tokens.push(Tok::Str(s));
                }
                _ => {
                    let mut s = String::new();
                    s.push(c);
                    while let Some(&(_, c2)) = chars.peek() {
                        if c2.is_whitespace() {
                            break;
                        }
                        s.push(c2);
                        chars.next();
                    }
                    tokens.push(Tok::Bare(s));
                }
            }
        }
        let mut ti = 0usize;
        while ti < tokens.len() {
            match &tokens[ti] {
                Tok::Bare(s) if s.starts_with('[') => {
                    let depth = s.matches('[').count();
                    let name = s.trim_matches(|c| c == '[' || c == ']');
                    let mut target = &mut doc.root;
                    for _ in 0..depth - 1 {
                        target = target
                            .children
                            .last_mut()
                            .ok_or("bracket depth past the tree")?;
                    }
                    target.children.push(AssetObj {
                        name: name.to_owned(),
                        ..Default::default()
                    });
                    ti += 1;
                }
                Tok::Bare(name) => {
                    let name = name.clone();
                    ti += 1;
                    let tag = match tokens.get(ti) {
                        Some(Tok::Bare(t)) => t.clone(),
                        _ => return Err(format!("member {name}: missing tag")),
                    };
                    ti += 1;
                    let count = match tokens.get(ti) {
                        Some(Tok::Bare(n)) => n.parse::<u32>().map_err(|e| e.to_string())?,
                        _ => return Err(format!("member {name}: missing count")),
                    };
                    ti += 1;
                    let value = match tag.as_str() {
                        "i" => {
                            let mut v = Vec::with_capacity(count as usize);
                            for _ in 0..count {
                                let x = match tokens.get(ti) {
                                    Some(Tok::Bare(s)) => s.parse::<i32>().map_err(|e| e.to_string())?,
                                    _ => return Err(format!("member {name}: missing i value")),
                                };
                                v.push(x);
                                ti += 1;
                            }
                            Value::I(v)
                        }
                        "f" => {
                            let mut v = Vec::with_capacity(count as usize);
                            for _ in 0..count {
                                let x = match tokens.get(ti) {
                                    Some(Tok::Bare(s)) => s.parse::<f32>().map_err(|e| e.to_string())?,
                                    _ => return Err(format!("member {name}: missing f value")),
                                };
                                v.push(x);
                                ti += 1;
                            }
                            Value::F(v)
                        }
                        "s" => {
                            let mut v = Vec::with_capacity(count as usize);
                            for _ in 0..count {
                                let x = match tokens.get(ti) {
                                    Some(Tok::Str(s)) => s.clone(),
                                    Some(Tok::Bare(s)) => s.clone(),
                                    None => return Err(format!("member {name}: missing s value")),
                                };
                                v.push(x);
                                ti += 1;
                            }
                            Value::S(v)
                        }
                        t => return Err(format!("unknown member tag {t:?}")),
                    };
                    doc.root.deepest_mut().members.push(Member { name, value });
                }
                Tok::Str(s) => return Err(format!("unexpected string token {s:?}")),
            }
        }
        Ok(doc)
    }

    /// Parse the BINARY form (marker `40 40 62 40`).
    pub fn parse(bytes: &[u8]) -> Result<PdxAssetDoc, String> {
        if bytes.len() < 4 || bytes[..4] != BINARY_MARKER {
            return Err("not a binary pdxasset (missing 40 40 62 40 marker)".into());
        }
        let mut doc = PdxAssetDoc::default();
        let mut pos = 4usize;
        let end = bytes.len();
        while pos < end {
            match bytes[pos] {
                0x21 => {
                    // '!' member
                    let mut c = pos + 1;
                    let namelen = *bytes.get(c).ok_or("truncated member")? as usize;
                    c += 1;
                    if c + namelen >= end {
                        return Err("member name past EOF".into());
                    }
                    let name =
                        String::from_utf8_lossy(&bytes[c..c + namelen]).into_owned();
                    c += namelen;
                    let tag = bytes[c];
                    c += 1;
                    let (count, _) = read_u32(bytes, c).ok_or("truncated count")?;
                    c += 4;
                    let value = match tag {
                        b'i' => {
                            let mut v = Vec::with_capacity(count as usize);
                            for _ in 0..count {
                                let (x, nc) =
                                    read_i32(bytes, c).ok_or("truncated i payload")?;
                                v.push(x);
                                c = nc;
                            }
                            Value::I(v)
                        }
                        b'f' => {
                            let mut v = Vec::with_capacity(count as usize);
                            for _ in 0..count {
                                let (x, nc) =
                                    read_f32(bytes, c).ok_or("truncated f payload")?;
                                v.push(x);
                                c = nc;
                            }
                            Value::F(v)
                        }
                        b's' => {
                            let mut v = Vec::with_capacity(count as usize);
                            for _ in 0..count {
                                let (slen, nc) =
                                    read_u32(bytes, c).ok_or("truncated s length")?;
                                c = nc;
                                if c + slen as usize > end {
                                    return Err("string past EOF".into());
                                }
                                v.push(String::from_utf8_lossy(
                                    &bytes[c..c + slen as usize],
                                )
                                .into_owned());
                                c += slen as usize;
                            }
                            Value::S(v)
                        }
                        t => return Err(format!("unknown member tag {t:#x} at {c:#x}")),
                    };
                    doc.root.deepest_mut().members.push(Member { name, value });
                    pos = c;
                }
                0x5B => {
                    // '['*N + name + '\0' — descend (N-1), push child
                    let mut n = 0usize;
                    while bytes.get(pos + n) == Some(&0x5B) {
                        n += 1;
                    }
                    let z = bytes[pos + n..]
                        .iter()
                        .position(|&b| b == 0)
                        .map(|i| pos + n + i)
                        .ok_or("object name without NUL")?;
                    let name =
                        String::from_utf8_lossy(&bytes[pos + n..z]).into_owned();
                    let mut target = &mut doc.root;
                    for _ in 0..n - 1 {
                        target = target
                            .children
                            .last_mut()
                            .ok_or("bracket depth past the tree")?;
                    }
                    target.children.push(AssetObj {
                        name,
                        ..Default::default()
                    });
                    pos = z + 1;
                }
                b => return Err(format!("unexpected token byte {b:#x} at {pos:#x}")),
            }
        }
        Ok(doc)
    }
}

fn read_u32(b: &[u8], p: usize) -> Option<(u32, usize)> {
    let raw = b.get(p..p + 4)?;
    Some((u32::from_le_bytes(raw.try_into().unwrap()), p + 4))
}
fn read_i32(b: &[u8], p: usize) -> Option<(i32, usize)> {
    let raw = b.get(p..p + 4)?;
    Some((i32::from_le_bytes(raw.try_into().unwrap()), p + 4))
}
fn read_f32(b: &[u8], p: usize) -> Option<(f32, usize)> {
    let raw = b.get(p..p + 4)?;
    Some((f32::from_le_bytes(raw.try_into().unwrap()), p + 4))
}

// ------------------------------------------------------------------
// The mesh semantic layer (sub_1026f2ea0's member surface)

/// One `mesh` object's renderable data + its material.
#[derive(Debug, Clone, Default)]
pub struct SubMesh {
    pub positions: Vec<f32>,   // p   — 3 per vertex (REQUIRED)
    pub normals: Vec<f32>,    // n   — 3 per vertex
    pub tangents: Vec<f32>,   // ta  — 4 per vertex (xyz + w handedness)
    pub uv0: Vec<f32>,        // u0  — 2 per vertex
    pub uv1: Vec<f32>,        // u1  — 2 per vertex (optional)
    pub indices: Vec<u32>,    // tri — triangle list
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    /// material.* : the shader effect name + the diff/n/spec DDS
    pub shader: String,
    pub diffuse: String,
    pub normal_map: String,
    pub specular: String,
    /// skin.* (skinned meshes): bones count + per-vertex 4 indices
    /// + 4 weights. The skeleton bind pose + animation evaluation
    /// = the named follow-up (static rendering uses identity).
    pub skin_indices: Vec<u32>,
    pub skin_weights: Vec<f32>,
}

/// A named locator (`locator` objects: p = position, q = quaternion,
/// tx = 4×4 matrix, pa = parent bone).
#[derive(Debug, Clone, Default)]
pub struct Locator {
    pub name: String,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
}

#[derive(Debug, Clone, Default)]
pub struct MeshAsset {
    pub submeshes: Vec<SubMesh>,
    pub locators: Vec<Locator>,
    pub bones: Vec<String>,
    /// true when any submesh carries a skin (the skinned pipeline).
    pub skinned: bool,
}

impl MeshAsset {
    /// Load a `.mesh` from the game dir — engine-faithful: a
    /// missing file falls back to `gfx/models/test_object.mesh`
    /// (pdxmeshtype.cpp:0xa1's own fallback).
    pub fn load(game_dir: &Path, rel: &str) -> Result<MeshAsset, String> {
        let path = game_dir.join(rel);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(_) => {
                // the engine's exact fallback + error path
                eprintln!(
                    "Could not find mesh file {} for {rel}, switching to gfx/models/test_object.mesh",
                    path.display()
                );
                std::fs::read(game_dir.join("gfx/models/test_object.mesh"))
                    .map_err(|e| e.to_string())?
            }
        };
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<MeshAsset, String> {
        let doc = PdxAssetDoc::parse_any(bytes)?;
        let mut out = MeshAsset::default();
        for obj in &doc.root.children {
            if obj.name != "object" {
                if obj.name == "locator" {
                    for l in &obj.children {
                        out.locators.push(Locator {
                            name: l.name.clone(),
                            pos: read3(l.floats("p")),
                            rot: read4(l.floats("q")),
                        });
                    }
                }
                continue;
            }
            for shape in &obj.children {
                if let Some(skel) = shape.child("skeleton") {
                    for bone in &skel.children {
                        out.bones.push(bone.name.clone());
                    }
                }
                if let Some(mesh) = shape.child("mesh") {
                    out.submeshes.push(parse_submesh(mesh)?);
                }
            }
        }
        out.skinned = out.submeshes.iter().any(|m| !m.skin_indices.is_empty());
        Ok(out)
    }
}

fn read3(v: Option<&[f32]>) -> [f32; 3] {
    match v {
        Some(s) if s.len() >= 3 => [s[0], s[1], s[2]],
        _ => [0.0; 3],
    }
}
fn read4(v: Option<&[f32]>) -> [f32; 4] {
    match v {
        Some(s) if s.len() >= 4 => [s[0], s[1], s[2], s[3]],
        _ => [0.0; 4],
    }
}

fn parse_submesh(mesh: &AssetObj) -> Result<SubMesh, String> {
    let mut sm = SubMesh::default();
    // p is REQUIRED (sub_1026f2ea0's null check)
    let p = mesh
        .floats("p")
        .ok_or_else(|| format!("mesh {:?}: missing required member p", mesh.name))?
        .to_vec();
    let verts = p.len() / 3;
    // the engine's own count checks (error strings verbatim)
    let check = |name: &str, v: Option<&[f32]>, want: usize| -> Result<Vec<f32>, String> {
        match v {
            Some(vals) if vals.len() != want => Err(format!(
                "Mesh {name:?} vertex <-> {name} count mismatch. ({:?} != {want})",
                vals.len()
            )),
            Some(vals) => Ok(vals.to_vec()),
            None => Ok(Vec::new()),
        }
    };
    sm.positions = p;
    sm.normals = check("n", mesh.floats("n"), verts * 3)?;
    sm.tangents = check("ta", mesh.floats("ta"), verts * 4)?;
    sm.uv0 = check("u0", mesh.floats("u0"), verts * 2)?;
    sm.uv1 = check("u1", mesh.floats("u1"), verts * 2)?;
    if let Some(tri) = mesh.ints("tri") {
        sm.indices = tri.iter().map(|&i| i as u32).collect();
    }
    if let Some(aabb) = mesh.child("aabb") {
        sm.aabb_min = read3(aabb.floats("min"));
        sm.aabb_max = read3(aabb.floats("max"));
    }
    if let Some(mat) = mesh.child("material") {
        sm.shader = mat.string("shader").unwrap_or_default().to_owned();
        sm.diffuse = mat.string("diff").unwrap_or_default().to_owned();
        sm.normal_map = mat.string("n").unwrap_or_default().to_owned();
        sm.specular = mat.string("spec").unwrap_or_default().to_owned();
    }
    if let Some(skin) = mesh.child("skin") {
        if let Some(ix) = skin.ints("ix") {
            sm.skin_indices = ix.iter().map(|&i| i as u32).collect();
        }
        if let Some(w) = skin.floats("w") {
            sm.skin_weights = w.to_vec();
        }
    }
    Ok(sm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn game_dir() -> Option<PathBuf> {
        std::env::var("HOI4_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    }

    fn all_meshes(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.join("gfx/models")];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().map(|x| x == "mesh").unwrap_or(false) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// THE differential: every member of every tagged union...
    /// — every shipped .mesh parses to the exact EOF with the
    /// decompiled framing (the same invariant the probe proved on
    /// the census files).
    #[test]
    fn all_shipped_meshes_parse_cleanly() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run game-data tests");
            return;
        };
        let meshes = all_meshes(&dir);
        assert!(meshes.len() > 350, "{} meshes", meshes.len());
        let (mut ok, mut fail) = (0usize, Vec::new());
        for p in &meshes {
            let bytes = match std::fs::read(p) {
                Ok(b) => b,
                Err(_) => continue,
            };
            match MeshAsset::parse(&bytes) {
                Ok(_) => ok += 1,
                Err(e) => fail.push(format!("{}: {e}", p.display())),
            }
        }
        assert!(
            fail.is_empty(),
            "{ok} ok, {} failed: {:#?}",
            fail.len(),
            fail.iter().take(10)
        );
    }

    /// Ground-truth counts from the probe dumps (naval mine + GER
    /// infantry): the census values are the oracle.
    #[test]
    fn naval_mine_ground_truth() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run game-data tests");
            return;
        };
        let a = MeshAsset::load(&dir, "gfx/models/naval_mine_enemy.mesh").unwrap();
        assert_eq!(a.submeshes.len(), 2);
        assert_eq!(a.submeshes[0].positions.len(), 1050); // 350 verts
        assert_eq!(a.submeshes[0].normals.len(), 1050);
        assert_eq!(a.submeshes[0].tangents.len(), 1400);
        assert_eq!(a.submeshes[0].uv0.len(), 700);
        assert_eq!(a.submeshes[0].indices.len(), 1050);
        assert_eq!(a.submeshes[0].shader, "PdxMeshAdvanced");
        // the census ground truth: submesh 0 (pCylinderShape1) is
        // the OUTLINE pass, submesh 1 (polySurface3Shape) the body
        assert_eq!(a.submeshes[0].diffuse, "naval_mine_outline_red.dds");
        assert_eq!(a.submeshes[1].diffuse, "naval_mine_diffuse.dds");
        assert_eq!(a.submeshes[0].aabb_min[0], -0.561475); // exact f32 bits
        assert!((a.submeshes[0].aabb_min[1] + 0.2119).abs() < 1e-4);
        assert!(!a.skinned);
    }

    #[test]
    fn ger_infantry_skinned_ground_truth() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run game-data tests");
            return;
        };
        let a = MeshAsset::load(&dir, "gfx/models/units/GER_infantry.mesh").unwrap();
        // 2 meshes: the body (1800 verts, PdxMeshAdvanced) + the
        // collision proxy (8 verts, shader "Collision")
        assert_eq!(a.submeshes.len(), 2);
        let body = &a.submeshes[0];
        assert_eq!(body.positions.len(), 5400); // 1800 verts
        assert_eq!(body.indices.len(), 8061);
        assert_eq!(body.shader, "PdxMeshAdvanced");
        assert_eq!(body.diffuse, "GER_infantry_diffuse.dds");
        assert_eq!(a.submeshes[1].shader, "Collision");
        assert_eq!(a.submeshes[1].positions.len(), 24); // 8 verts
        assert!(a.skinned);
        assert_eq!(body.skin_indices.len(), 7200); // 4/vertex
        assert_eq!(body.skin_weights.len(), 7200);
        assert!(!a.bones.is_empty(), "skeleton bones");
        assert!(!a.locators.is_empty(), "locators");
        // a locator's ground truth (left_foot; probe printed 4 decimals)
        let lf = a.locators.iter().find(|l| l.name == "left_foot").unwrap();
        for (got, want) in lf.pos.iter().zip([0.0519f32, -0.0914, 0.2609]) {
            assert!((got - want).abs() < 5e-4, "{got} != {want}");
        }
    }

    /// The TEXT form ships in real data
    /// (anim_blend_test/anim_blend_test_char.mesh).
    #[test]
    fn text_form_mesh_parses() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run game-data tests");
            return;
        };
        let a = MeshAsset::load(&dir, "gfx/models/anim_blend_test/anim_blend_test_char.mesh")
            .unwrap();
        assert!(!a.submeshes.is_empty());
        assert_eq!(a.submeshes[0].positions.len(), 5982); // the file's own count
    }

    /// Missing-file semantics: the engine's own fallback to
    /// test_object.mesh (pdxmeshtype.cpp:0xa1).
    #[test]
    fn missing_file_falls_back_to_test_object() {
        let Some(dir) = game_dir() else {
            eprintln!("skipping: set HOI4_DIR to run game-data tests");
            return;
        };
        let a = MeshAsset::load(&dir, "gfx/models/NO_SUCH.mesh");
        assert!(a.is_ok(), "fallback: {:?}", a.err());
    }
}
