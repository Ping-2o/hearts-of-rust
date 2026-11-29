//! hoi4gui — native GUI editor for HOI4 career profiles (`.pr`), save games
//! (`.hoi4`, including ironman) and Clausewitz text files.
//!
//! Built on the verified `hoi4tools` library: byte-exact parsing, surgical
//! in-place edits for fixed-width scalars, structure-preserving re-parse for
//! strings, `.bak` backups on save. The tree is rendered lazily (a save has
//! millions of nodes) and large child lists are paginated.

use eframe::egui;
use hoi4tools::main_helpers::{apply_edit, load, save};
use hoi4tools::model::{Doc, NONE, OPEN};
use hoi4tools::path::resolve;
use hoi4tools::render::{count_nodes, find_collect};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320.0, 860.0])
            .with_title("hoi4gui — HOI4 profile & save editor"),
        ..Default::default()
    };
    eframe::run_native(
        "hoi4gui",
        opts,
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
}

// ---------------------------------------------------------------------------
// UI state (kept separate from the document so borrows stay disjoint)
// ---------------------------------------------------------------------------
struct UiState {
    dirty: bool,
    status: String,
    selected: Option<String>,
    edit_target: Option<String>,
    edit_buf: String,
    path_buf: String,
    search_buf: String,
    search_results: Vec<(String, String)>,
    expanded: HashSet<String>,
    shown: HashMap<String, usize>,
    pending_reload: bool,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            dirty: false,
            status: "open a .hoi4 / .pr file to begin".into(),
            selected: None,
            edit_target: None,
            edit_buf: String::new(),
            path_buf: String::new(),
            search_buf: String::new(),
            search_results: Vec::new(),
            expanded: HashSet::new(),
            shown: HashMap::new(),
            pending_reload: false,
        }
    }
}

impl UiState {
    fn reset_document_state(&mut self) {
        self.dirty = false;
        self.selected = None;
        self.edit_target = None;
        self.edit_buf.clear();
        self.path_buf.clear();
        self.search_results.clear();
        self.expanded.clear();
        self.shown.clear();
        self.pending_reload = false;
    }
}

#[derive(Default)]
struct App {
    doc: Option<Doc>,
    state: UiState,
}

impl App {
    // -- file operations ----------------------------------------------------
    fn open_file(&mut self, p: PathBuf) {
        let started = Instant::now();
        match load(&p.to_string_lossy(), None) {
            Ok(doc) => {
                let ms = started.elapsed().as_millis();
                self.state.reset_document_state();
                self.state.status = format!(
                    "loaded {} — {} ({} bytes, {} nodes, {} ms)",
                    p.display(),
                    doc.fmt.name(),
                    doc.data.len(),
                    count_nodes(&doc),
                    ms
                );
                self.doc = Some(doc);
            }
            Err(e) => {
                self.state.status = format!("cannot open {}: {e}", p.display());
            }
        }
    }

    fn do_reload(&mut self) {
        let Some(doc) = self.doc.as_ref() else { return };
        let p = doc.path.clone();
        self.open_file(PathBuf::from(p));
    }

    fn do_save(&mut self) {
        let Some(doc) = self.doc.as_ref() else { return };
        match save(&doc.path, &doc.path, &doc.data, true) {
            Ok(n) => {
                self.state.dirty = false;
                self.state.status = format!("saved {n} bytes -> {} (.bak kept)", doc.path);
            }
            Err(e) => self.state.status = format!("save failed: {e}"),
        }
    }

    fn do_save_as(&mut self) {
        let Some(doc) = self.doc.as_ref() else { return };
        let file_name = std::path::Path::new(&doc.path)
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("save.hoi4")
            .to_string();
        let ext = std::path::Path::new(&file_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("hoi4")
            .to_string();
        let Some(target) = rfd::FileDialog::new()
            .set_title("Save as")
            .add_filter(&format!("{ext} files"), &[ext.as_str()])
            .set_file_name(&file_name)
            .save_file()
        else {
            return;
        };
        let tp = target.to_string_lossy().to_string();
        match save(&tp, &doc.path, &doc.data, true) {
            Ok(n) => {
                if let Some(d) = self.doc.as_mut() {
                    d.path = tp.clone();
                }
                self.state.dirty = false;
                self.state.status = format!("saved {n} bytes -> {tp}");
            }
            Err(e) => self.state.status = format!("save failed: {e}"),
        }
    }

    fn do_verify(&mut self) {
        let Some(doc) = self.doc.as_ref() else { return };
        if doc.fmt == hoi4tools::model::Format::Text {
            self.state.status =
                "text format: structural parse OK (text has no byte-perfect re-encode)".into();
        } else {
            let rt = hoi4tools::binary::serialize(doc);
            if rt == doc.data {
                self.state.status = "ROUND-TRIP: byte-perfect OK".into();
            } else {
                self.state.status =
                    "ROUND-TRIP: MISMATCH — in-memory state is not byte-exact".into();
            }
        }
    }

    // -- navigation ---------------------------------------------------------
    fn jump_to(&mut self, path: &str) {
        self.state.selected = Some(path.to_string());
        self.expand_to(path);
    }

    fn expand_to(&mut self, path: &str) {
        let Some(doc) = self.doc.as_ref() else { return };
        let mut prefix = String::new();
        for seg in path.split('.') {
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(seg);
            if let Ok(idx) = resolve(doc, &prefix) {
                if doc.nodes[idx as usize].lex == OPEN {
                    self.state.expanded.insert(prefix.clone());
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// eframe app
// ---------------------------------------------------------------------------
impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // drag & drop
        let dropped: Option<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().find_map(|d| d.path.clone()));
        if let Some(p) = dropped {
            self.open_file(p);
        }

        egui::TopBottomPanel::top("topbar").show(ctx, |ui| {
            self.top_bar(ui);
            ui.add_space(3.0);
            self.toolbar(ui);
        });
        egui::TopBottomPanel::bottom("statusbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if self.state.dirty {
                    ui.colored_label(egui::Color32::GOLD, "● unsaved changes");
                    ui.separator();
                }
                ui.label(self.state.status.clone());
            });
        });

        if !self.state.search_results.is_empty() {
            egui::SidePanel::left("searchres")
                .min_width(360.0)
                .default_width(460.0)
                .resizable(true)
                .show(ctx, |ui| {
                    let mut jump: Option<String> = None;
                    ui.horizontal(|ui| {
                        ui.strong(format!("{} matches", self.state.search_results.len()));
                        if ui.small_button("clear").clicked() {
                            self.state.search_results.clear();
                        }
                    });
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (p, v) in &self.state.search_results {
                            let label = format!("{p} = {v}");
                            if ui
                                .selectable_label(false, egui::RichText::new(label).small())
                                .clicked()
                            {
                                jump = Some(p.clone());
                            }
                        }
                    });
                    if let Some(p) = jump {
                        self.jump_to(&p);
                    }
                });
        }

        // inspector (may produce an edit action)
        let action = {
            let mut action = None;
            egui::SidePanel::right("inspector")
                .min_width(300.0)
                .default_width(380.0)
                .resizable(true)
                .show(ctx, |ui| {
                    if let Some(doc) = self.doc.as_ref() {
                        action = inspector(ui, doc, &mut self.state);
                    } else {
                        ui.weak("no file open");
                    }
                });
            action
        };
        if let Some((path, value)) = action {
            let resolved = self.doc.as_ref().and_then(|d| resolve(d, &path).ok());
            match resolved {
                Some(idx) => {
                    let old = self.doc.as_ref().map(|d| d.plain(idx)).unwrap_or_default();
                    let result = self
                        .doc
                        .as_mut()
                        .map(|doc| apply_edit(doc, idx, &value))
                        .unwrap_or_else(|| Err("no document".into()));
                    match result {
                        Ok(()) => {
                            let new = self
                                .doc
                                .as_ref()
                                .map(|d| d.plain(idx))
                                .unwrap_or_default();
                            self.state.dirty = true;
                            self.state.status = format!("set {path}: {old} -> {new}");
                        }
                        Err(e) => self.state.status = format!("edit failed: {e}"),
                    }
                }
                None => self.state.status = format!("cannot resolve {path:?}"),
            }
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.state.pending_reload {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        egui::Color32::GOLD,
                        "Discard unsaved changes and reload from disk?",
                    );
                    if ui.button("Reload now").clicked() {
                        self.state.pending_reload = false;
                        self.do_reload();
                    }
                    if ui.button("Cancel").clicked() {
                        self.state.pending_reload = false;
                    }
                });
                ui.separator();
            }
            match self.doc.as_ref() {
                Some(doc) => show_tree(ui, doc, &mut self.state),
                None => self.welcome(ui),
            }
        });
    }
}

// ---------------------------------------------------------------------------
// panels
// ---------------------------------------------------------------------------
impl App {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Open…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("HOI4 files", &["hoi4", "pr", "txt"])
                    .add_filter("All files", &["*"])
                    .pick_file()
                {
                    self.open_file(p);
                }
            }
            let has = self.doc.is_some();
            if ui.add_enabled(has, egui::Button::new("Reload")).clicked() {
                if self.state.dirty {
                    self.state.pending_reload = true;
                } else {
                    self.do_reload();
                }
            }
            if ui
                .add_enabled(has && self.state.dirty, egui::Button::new("Save"))
                .clicked()
            {
                self.do_save();
            }
            if ui
                .add_enabled(has, egui::Button::new("Save as…"))
                .clicked()
            {
                self.do_save_as();
            }
            if ui
                .add_enabled(has, egui::Button::new("Verify"))
                .clicked()
            {
                self.do_verify();
            }
            ui.separator();
            if let Some(doc) = self.doc.as_ref() {
                ui.weak(format!(
                    "{} — {} — {} nodes",
                    doc.path,
                    doc.fmt.name(),
                    count_nodes(doc)
                ));
            }
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Path:");
            let resp = ui.text_edit_singleline(&mut self.state.path_buf);
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (enter || ui.button("Go").clicked()) && !self.state.path_buf.trim().is_empty() {
                let p = self.state.path_buf.trim().to_string();
                if let Some(doc) = self.doc.as_ref() {
                    match resolve(doc, &p) {
                        Ok(_) => self.jump_to(&p),
                        Err(e) => self.state.status = format!("path error: {e}"),
                    }
                }
            }
            ui.separator();
            ui.strong("Find:");
            let resp = ui.text_edit_singleline(&mut self.state.search_buf);
            let enter2 = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (enter2 || ui.button("Search").clicked())
                && !self.state.search_buf.trim().is_empty()
            {
                if let Some(doc) = self.doc.as_ref() {
                    let t = Instant::now();
                    let res = find_collect(doc, self.state.search_buf.trim(), 500);
                    self.state.status =
                        format!("{} matches in {} ms", res.len(), t.elapsed().as_millis());
                    self.state.search_results = res;
                }
            }
            if ui.button("Clear results").clicked() {
                self.state.search_results.clear();
            }
        });
    }

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 3.0);
            ui.heading("hoi4gui");
            ui.label("HOI4 career profile (.pr) and save game (.hoi4) editor");
            ui.add_space(12.0);
            if ui.button("Open a file…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("HOI4 files", &["hoi4", "pr", "txt"])
                    .add_filter("All files", &["*"])
                    .pick_file()
                {
                    self.open_file(p);
                }
            }
            ui.add_space(12.0);
            ui.weak("…or drop a file anywhere in this window");
            ui.add_space(24.0);
            ui.weak(
                "ironman saves parse byte-perfect · edits are surgical · .bak backups on save",
            );
        });
    }
}

// ---------------------------------------------------------------------------
// tree (lazy, paginated)
// ---------------------------------------------------------------------------
const PAGE: usize = 300;

fn show_tree(ui: &mut egui::Ui, doc: &Doc, st: &mut UiState) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            show_items(ui, doc, st, doc.root(), "", 0);
        });
}

fn show_items(
    ui: &mut egui::Ui,
    doc: &Doc,
    st: &mut UiState,
    parent: u32,
    prefix: &str,
    depth: usize,
) {
    if depth > 64 {
        ui.weak("… (max display depth reached)");
        return;
    }
    let cap = st.shown.get(prefix).copied().unwrap_or(PAGE);
    let total = doc.nodes[parent as usize].nkids as usize;

    // count duplicate key names among the visible slice so we can emit
    // `name#[occ]` segments that the resolver understands
    let mut name_totals: HashMap<String, u32> = HashMap::new();
    let mut name_seen: HashMap<String, u32> = HashMap::new();
    for c in doc.kids(parent).take(cap) {
        if let Some(n) = doc.key_name(&doc.nodes[c]) {
            *name_totals.entry(n).or_insert(0) += 1;
        }
    }

    let mut shown = 0usize;
    let mut bare_pos = 0usize;
    for child in doc.kids(parent) {
        if shown >= cap {
            let remaining = total - shown;
            if ui
                .button(format!("… show {remaining} more (of {total})"))
                .clicked()
            {
                *st.shown.entry(prefix.to_string()).or_insert(PAGE) += 2000;
            }
            break;
        }
        shown += 1;

        let node = doc.nodes[child];
        let seg = if node.key == NONE {
            let p = bare_pos;
            bare_pos += 1;
            format!("[{p}]")
        } else if let Some(n) = doc.key_name(&doc.nodes[child]) {
            let tot = name_totals.get(&n).copied().unwrap_or(1);
            if tot > 1 {
                let occ = name_seen.entry(n.clone()).or_insert(0);
                let o = *occ;
                *occ += 1;
                format!("{n}#{o}")
            } else {
                n
            }
        } else {
            doc.key_display(&doc.nodes[child]).unwrap_or_default()
        };
        let full = if prefix.is_empty() {
            seg.clone()
        } else {
            format!("{prefix}.{seg}")
        };
        let selected = st.selected.as_deref() == Some(full.as_str());

        ui.horizontal(|ui| {
            ui.add_space(depth.min(28) as f32 * 16.0);
            if node.lex == OPEN {
                let open = st.expanded.contains(&full);
                let arrow = if open { "▾" } else { "▸" };
                let label = format!("{arrow} {seg} = {{ {}}}", node.nkids);
                if ui
                    .selectable_label(selected, egui::RichText::new(label).strong())
                    .clicked()
                {
                    st.selected = Some(full.clone());
                    if open {
                        st.expanded.remove(&full);
                    } else {
                        st.expanded.insert(full.clone());
                    }
                }
            } else {
                let val = doc.plain(child as u32);
                let label = format!("{seg} = {val}");
                if ui.selectable_label(selected, label).clicked() {
                    st.selected = Some(full.clone());
                }
            }
        });
        if node.lex == OPEN && st.expanded.contains(&full) {
            show_items(ui, doc, st, child as u32, &full, depth + 1);
        }
    }
}

// ---------------------------------------------------------------------------
// inspector
// ---------------------------------------------------------------------------
/// Returns `Some((path, value))` when the user applied an edit.
fn inspector(ui: &mut egui::Ui, doc: &Doc, st: &mut UiState) -> Option<(String, String)> {
    ui.heading("Inspector");
    ui.add_space(4.0);
    let p = st.selected.clone()?;
    let idx = match resolve(doc, &p) {
        Ok(i) => i,
        Err(e) => {
            ui.colored_label(egui::Color32::RED, format!("path: {p}\n{e}"));
            return None;
        }
    };
    let node = doc.nodes[idx as usize];
    ui.label(egui::RichText::new("path").weak());
    ui.label(p.as_str());
    ui.label(egui::RichText::new("type").weak());
    ui.label(doc.type_tag(idx));
    if node.lex == OPEN {
        ui.label(egui::RichText::new("value").weak());
        ui.label(format!("container ({} children)", node.nkids));
        ui.add_space(6.0);
        ui.weak("select a scalar to edit it");
        return None;
    }

    let cur = doc.plain(idx);
    ui.label(egui::RichText::new("value").weak());
    ui.monospace(cur.as_str());

    // sync the edit buffer when the selection changed
    if st.edit_target.as_deref() != Some(p.as_str()) {
        st.edit_buf = cur.clone();
        st.edit_target = Some(p.clone());
    }

    ui.add_space(8.0);
    ui.strong("New value:");
    let mut apply = false;
    let resp = ui.text_edit_singleline(&mut st.edit_buf);
    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        apply = true;
    }
    if ui.button("Apply").clicked() {
        apply = true;
    }
    if apply {
        return Some((p.clone(), st.edit_buf.clone()));
    }
    None
}
