//! Interactive Save / Load Menu modal UI (`*.cwsave` slot browser).
//!
//! Renders HOI4's shipped `"ingamemenu_save"` / `"ingamemenu_load"` windows and
//! `"savegame_item"` templates (`interface/ingamemenu.gui`) via
//! [`Screen::load_with_bindings`]. Falls back to a lightweight synthetic layout
//! only when `ui.gui.windows` lacks the shipped windows (headless unit tests).

use crate::screens::{
    GridEntrySpec, GuiBindings, LoadedFont, Screen, ScreenQuad, ScreenWidget, TexId, TexKey,
    TextureSink, Ui, UiViewState,
};
use crate::ui_bind::{decode_image_file, normalize_tex_path};
use cw_ui::loc::styled_runs;
use cw_ui::{Rgba, SpriteDef, SpriteKind};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const SOLID_WHITE_KEY: &str = "__cwgui_solid_white__";
const SAVE_EXT: &str = "cwsave";

/// Metadata for a single `*.cwsave` file discovered in the save directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveSlotEntry {
    pub name: String,
    pub path: PathBuf,
    pub modified_secs: u64,
    pub size_bytes: u64,
}

/// Active tab of the Save / Load modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveMenuMode {
    Save,
    Load,
}

/// Live UI state for the Save / Load modal dialog.
#[derive(Clone, Debug)]
pub struct SaveMenuState {
    pub mode: SaveMenuMode,
    pub save_dir: PathBuf,
    pub entries: Vec<SaveSlotEntry>,
    pub selected: Option<usize>,
    pub status_msg: Option<String>,
    pub scroll_y: f32,
}

impl SaveMenuState {
    /// Open a new save/load menu scanning `save_dir` immediately.
    pub fn open(mode: SaveMenuMode, save_dir: PathBuf) -> Self {
        let entries = scan_saves(&save_dir);
        let selected = (!entries.is_empty()).then_some(0);
        Self {
            mode,
            save_dir,
            entries,
            selected,
            status_msg: None,
            scroll_y: 0.0,
        }
    }

    /// Re-scan `self.save_dir` and clamp `self.selected` and `self.scroll_y`.
    pub fn refresh(&mut self) {
        self.entries = scan_saves(&self.save_dir);
        self.selected = match self.selected {
            Some(i) if i < self.entries.len() => Some(i),
            _ if !self.entries.is_empty() => Some(0),
            _ => None,
        };
        let max_scroll = (self.entries.len() as f32 * 55.0 - 296.0).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
    }
}

/// Action returned by [`handle_save_menu_click`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveMenuAction {
    None,
    QuickSave(PathBuf),
    SaveNamed(PathBuf),
    LoadFile(PathBuf),
    DeleteFile(PathBuf),
    SwitchMode(SaveMenuMode),
    Close,
}

/// Default per-user save directory:
/// `$HOME/.local/share/rewritten-hoi4/saves` on Unix, or `saves/` fallback.
pub fn default_save_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("rewritten-hoi4")
            .join("saves");
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(profile)
            .join(".local")
            .join("share")
            .join("rewritten-hoi4")
            .join("saves");
    }
    PathBuf::from("saves")
}

/// Scan `dir` for `*.cwsave` files, sorted newest-first (`modified_secs` desc).
pub fn scan_saves(dir: &Path) -> Vec<SaveSlotEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in rd.flatten() {
        let path = item.path();
        if !path.is_file() {
            continue;
        }
        let is_save = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case(SAVE_EXT))
            .unwrap_or(false);
        if !is_save {
            continue;
        }
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let modified_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .or_else(|| path.file_name().and_then(|s| s.to_str()))
            .unwrap_or("save")
            .to_string();
        entries.push(SaveSlotEntry {
            name,
            path,
            modified_secs,
            size_bytes: meta.len(),
        });
    }

    entries.sort_by(|a, b| {
        b.modified_secs
            .cmp(&a.modified_secs)
            .then_with(|| a.name.cmp(&b.name))
    });
    entries
}

/// Compute the next non-colliding save file path under `dir`, e.g.
/// `GER_1936_01_01.cwsave`, incrementing `_2`, `_3`, ... if already present.
pub fn next_save_filename(dir: &Path, tag: &str, date_slug: &str) -> PathBuf {
    let clean_tag = sanitize_slug(tag, "UNK");
    let clean_date = sanitize_slug(date_slug, "save");
    let base = format!("{clean_tag}_{clean_date}");
    let first = dir.join(format!("{base}.{SAVE_EXT}"));
    if !first.exists() {
        return first;
    }
    let mut suffix = 2u32;
    loop {
        let candidate = dir.join(format!("{base}_{suffix}.{SAVE_EXT}"));
        if !candidate.exists() {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}

/// Ensure the parent directory of a save path exists before anything writes to
/// it (the writer may live outside this module, e.g. `main.rs`/`cw-world`).
fn ensure_parent_dir(path: &Path) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
}

/// Route a widget click inside the Save / Load menu into a [`SaveMenuAction`].
pub fn handle_save_menu_click(
    widget_name: &str,
    menu: &mut SaveMenuState,
    tag: &str,
    date_slug: &str,
) -> SaveMenuAction {
    if let Some(idx_str) = widget_name.strip_prefix("save_slot:") {
        if let Ok(idx) = idx_str.parse::<usize>() {
            if idx < menu.entries.len() {
                menu.selected = Some(idx);
            }
        }
        return SaveMenuAction::None;
    }

    if let Some(idx_str) = widget_name.strip_prefix("save_del_idx:") {
        if let Ok(idx) = idx_str.parse::<usize>() {
            if let Some(entry) = menu.entries.get(idx) {
                return SaveMenuAction::DeleteFile(entry.path.clone());
            }
        }
        return SaveMenuAction::None;
    }

    match widget_name {
        "save_mode_save" => {
            menu.mode = SaveMenuMode::Save;
            SaveMenuAction::SwitchMode(SaveMenuMode::Save)
        }
        "save_mode_load" => {
            menu.mode = SaveMenuMode::Load;
            SaveMenuAction::SwitchMode(SaveMenuMode::Load)
        }
        "save_quick" => {
            let path = next_save_filename(&menu.save_dir, tag, date_slug);
            ensure_parent_dir(&path);
            SaveMenuAction::QuickSave(path)
        }
        "save_named" => {
            let path = if let Some(entry) = menu.selected.and_then(|i| menu.entries.get(i)) {
                entry.path.clone()
            } else {
                next_save_filename(&menu.save_dir, tag, date_slug)
            };
            ensure_parent_dir(&path);
            SaveMenuAction::SaveNamed(path)
        }
        "save_load_sel" => {
            if let Some(entry) = menu.selected.and_then(|i| menu.entries.get(i)) {
                SaveMenuAction::LoadFile(entry.path.clone())
            } else {
                menu.status_msg = Some("Select a save slot first.".to_string());
                SaveMenuAction::None
            }
        }
        "save_del_sel" => {
            if let Some(entry) = menu.selected.and_then(|i| menu.entries.get(i)) {
                SaveMenuAction::DeleteFile(entry.path.clone())
            } else {
                menu.status_msg = Some("Select a save slot to delete.".to_string());
                SaveMenuAction::None
            }
        }
        "save_scroll_prev" => {
            if !menu.entries.is_empty() {
                let next = menu.selected.unwrap_or(0).saturating_sub(1);
                menu.selected = Some(next);
                menu.scroll_y = (menu.scroll_y - 55.0).max(0.0);
            }
            SaveMenuAction::None
        }
        "save_scroll_next" => {
            if !menu.entries.is_empty() {
                let last = menu.entries.len() - 1;
                let next = menu.selected.map(|i| (i + 1).min(last)).unwrap_or(0);
                menu.selected = Some(next);
                let max_scroll = (menu.entries.len() as f32 * 55.0 - 296.0).max(0.0);
                menu.scroll_y = (menu.scroll_y + 55.0).min(max_scroll);
            }
            SaveMenuAction::None
        }
        "close_button" | "save_close" => SaveMenuAction::Close,
        _ => SaveMenuAction::None,
    }
}

/// Build the centered Save / Load modal [`Screen`].
///
/// Loads HOI4's shipped `"ingamemenu_save"` (when `menu.mode == SaveMenuMode::Save`)
/// or `"ingamemenu_load"` (`interface/ingamemenu.gui`) via [`Screen::load_with_bindings`]
/// and stamps real `"savegame_item"` templates inside `"games_grid"`. Falls back to a
/// minimal synthetic layout only when `ui.gui.windows` does not contain the shipped window.
pub fn build_save_menu_screen(
    ui: &Ui,
    menu: &SaveMenuState,
    tag: &str,
    date_slug: &str,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let window_name = match menu.mode {
        SaveMenuMode::Save => "ingamemenu_save",
        SaveMenuMode::Load => "ingamemenu_load",
    };
    if ui.gui.windows.contains_key(window_name) {
        if let Ok(screen) = build_save_menu_gui(ui, window_name, menu, tag, date_slug, viewport, sink)
        {
            return screen;
        }
    }
    build_save_menu_fallback(ui, menu, tag, date_slug, viewport, sink)
}

fn build_save_menu_gui(
    ui: &Ui,
    window_name: &str,
    menu: &SaveMenuState,
    tag: &str,
    date_slug: &str,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Result<Screen, String> {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let mut bindings = GuiBindings::default();

    // Mode tabs: localgames_tab -> Load, remotegames_tab -> Save.
    bindings
        .click_ids
        .insert("localgames_tab".to_string(), "save_mode_load".to_string());
    bindings
        .click_ids
        .insert("remotegames_tab".to_string(), "save_mode_save".to_string());
    bindings.frames.insert(
        "localgames_tab".to_string(),
        if menu.mode == SaveMenuMode::Load { 1 } else { 0 },
    );
    bindings.frames.insert(
        "remotegames_tab".to_string(),
        if menu.mode == SaveMenuMode::Save { 1 } else { 0 },
    );
    bindings
        .texts
        .insert("localgames_label".to_string(), "Load".to_string());
    bindings
        .texts
        .insert("cloudgames_label".to_string(), "Save".to_string());

    // Action buttons + default filename + disk quota/status banner.
    bindings
        .click_ids
        .insert("save".to_string(), "save_quick".to_string());
    bindings
        .click_ids
        .insert("load".to_string(), "save_load_sel".to_string());
    bindings
        .click_ids
        .insert("cancel".to_string(), "close_button".to_string());
    bindings
        .texts
        .insert("game_name".to_string(), format!("{tag}_{date_slug}"));
    bindings.texts.insert(
        "disk_quota".to_string(),
        menu.status_msg
            .clone()
            .unwrap_or_else(|| format!("{} saves", menu.entries.len())),
    );
    bindings
        .scroll_offsets
        .insert("games_grid".to_string(), (0.0, menu.scroll_y.max(0.0)));

    // Populate `games_grid` with shipped `savegame_item` templates.
    if ui.gui.windows.contains_key("savegame_item") {
        let has_masked_small_flag = ui.gfx.sprites.contains_key("GFX_flag_small2");
        let mut items = Vec::with_capacity(menu.entries.len());
        for (i, entry) in menu.entries.iter().enumerate() {
            let mut eb = GuiBindings::default();
            let selected = menu.selected == Some(i);
            eb.click_ids
                .insert("BackgroundButton".to_string(), format!("save_slot:{i}"));
            eb.frames
                .insert("BackgroundButton".to_string(), if selected { 1 } else { 0 });
            eb.texts.insert("name".to_string(), entry.name.clone());
            eb.texts
                .insert("date".to_string(), format_size_bytes(entry.size_bytes));
            let flag_tag = tag_from_filename_or_default(&entry.name, tag);
            if has_masked_small_flag {
                eb.sprites
                    .insert("player_shield".to_string(), "GFX_flag_small2".to_string());
                eb.hidden.insert("player_shield_overlay".to_string());
            }
            eb.flags
                .insert("player_shield".to_string(), (flag_tag, "neutrality".to_string()));
            eb.click_ids
                .insert("delete".to_string(), format!("save_del_idx:{i}"));
            for hidden_name in [
                "cloud_file",
                "ironman_icon",
                "tutorial_icon",
                "missing_dlc_sign",
            ] {
                eb.hidden.insert(hidden_name.to_string());
            }
            items.push(GridEntrySpec {
                template: "savegame_item".to_string(),
                pos_override: None,
                bindings: eb,
            });
        }
        bindings.grid_items.insert("games_grid".to_string(), items);
    }

    let mut state = UiViewState::default();
    if !tag.is_empty() {
        state.player_tag = tag.to_string();
    }
    Screen::load_with_bindings(ui, window_name, (0.0, 0.0, vw, vh), &state, &bindings, sink)
}

fn tag_from_filename_or_default(name: &str, fallback: &str) -> String {
    if let Some(prefix) = name.split('_').next() {
        if prefix.len() == 3 && prefix.bytes().all(|b| b.is_ascii_alphanumeric()) {
            let up = prefix.to_ascii_uppercase();
            if up.as_bytes()[0].is_ascii_alphabetic() {
                return up;
            }
        }
    }
    if fallback.len() == 3 && fallback.bytes().all(|b| b.is_ascii_alphanumeric()) {
        fallback.to_ascii_uppercase()
    } else {
        "GER".to_string()
    }
}

/// Synthetic fallback used ONLY when `ui.gui.windows` does not contain
/// `"ingamemenu_save"` / `"ingamemenu_load"` (headless unit tests).
fn build_save_menu_fallback(
    ui: &Ui,
    menu: &SaveMenuState,
    tag: &str,
    date_slug: &str,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };

    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let pw = (vw - 80.0).clamp(460.0, 580.0).min(vw);
    let ph = (vh - 80.0).clamp(380.0, 500.0).min(vh);
    let px = ((vw - pw) * 0.5).max(0.0);
    let py = ((vh - ph) * 0.5).max(0.0);
    let pad = 18.0;
    let inner_x = px + pad;
    let inner_w = (pw - pad * 2.0).max(120.0);

    let white_tex = ensure_solid_white(sink);

    // 1. Subtle modal backdrop scrim (absorbs map clicks behind the modal).
    let mut scrim_q = Vec::new();
    push_rect(
        &mut screen,
        white_tex,
        (0.0, 0.0),
        (vw, vh),
        [0.02, 0.03, 0.04, 0.45],
        None,
        &mut scrim_q,
    );
    screen.widgets.push(ScreenWidget {
        name: "save_modal_scrim".to_string(),
        kind: "background",
        rect: (0.0, 0.0, vw, vh),
        quads: scrim_q,
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: false,
        always_transparent: false,
        no_down_effect: true,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // 2. Centered modal panel using `GFX_tiled_plain_bg` (or dark slate fallback).
    let mut bg_q = Vec::new();
    if !push_sprite_panel(
        &mut screen,
        ui,
        "GFX_tiled_plain_bg",
        (px, py),
        (pw, ph),
        None,
        sink,
        &mut bg_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (px, py),
            (pw, ph),
            [0.10, 0.12, 0.13, 0.96],
            None,
            &mut bg_q,
        );
    }
    push_border(
        &mut screen,
        white_tex,
        (px, py),
        (pw, ph),
        2.0,
        [0.58, 0.49, 0.30, 0.95],
        None,
        &mut bg_q,
    );
    screen.widgets.push(ScreenWidget {
        name: "save_modal_bg".to_string(),
        kind: "background",
        rect: (px, py, pw, ph),
        quads: bg_q,
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: false,
        always_transparent: false,
        no_down_effect: true,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // 3. Header bar + title ("SAVE GAME" / "LOAD GAME") + close button.
    let header_h = 38.0;
    let mut hdr_q = Vec::new();
    push_rect(
        &mut screen,
        white_tex,
        (px + 2.0, py + 2.0),
        (pw - 4.0, header_h),
        [0.06, 0.08, 0.09, 0.88],
        None,
        &mut hdr_q,
    );
    let title = match menu.mode {
        SaveMenuMode::Save => "SAVE GAME",
        SaveMenuMode::Load => "LOAD GAME",
    };
    push_text_line(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20b", "hoi_18mbs", "hoi_16mbs"],
        title,
        (inner_x, py + 6.0),
        (inner_w - 36.0, 28.0),
        [0.94, 0.87, 0.68, 1.0],
        "center",
        "center",
        false,
        None,
        sink,
    );

    let close_sz = 26.0;
    let close_pos = (px + pw - close_sz - 8.0, py + 8.0);
    let mut close_q = Vec::new();
    if !push_sprite_simple(
        &mut screen,
        ui,
        "GFX_closebutton",
        close_pos,
        (close_sz, close_sz),
        [1.0; 4],
        None,
        sink,
        &mut close_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            close_pos,
            (close_sz, close_sz),
            [0.36, 0.14, 0.14, 0.95],
            None,
            &mut close_q,
        );
        push_text_line(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "X",
            close_pos,
            (close_sz, close_sz),
            [1.0, 0.95, 0.9, 1.0],
            "center",
            "center",
            false,
            None,
            sink,
        );
    }
    push_button_widget(&mut screen, "close_button", close_pos, (close_sz, close_sz), close_q);

    // 4. Mode toggle tabs (`save_mode_save`, `save_mode_load`).
    let tab_y = py + header_h + 10.0;
    let tab_h = 32.0;
    let tab_gap = 8.0;
    let tab_w = (inner_w - tab_gap) * 0.5;
    for (idx, (m, name, label)) in [
        (SaveMenuMode::Save, "save_mode_save", "Save"),
        (SaveMenuMode::Load, "save_mode_load", "Load"),
    ]
    .into_iter()
    .enumerate()
    {
        let tx = inner_x + idx as f32 * (tab_w + tab_gap);
        let active = menu.mode == m;
        let mut tq = Vec::new();
        push_rect(
            &mut screen,
            white_tex,
            (tx, tab_y),
            (tab_w, tab_h),
            if active {
                [0.24, 0.27, 0.21, 0.98]
            } else {
                [0.13, 0.15, 0.17, 0.92]
            },
            None,
            &mut tq,
        );
        push_border(
            &mut screen,
            white_tex,
            (tx, tab_y),
            (tab_w, tab_h),
            if active { 2.0 } else { 1.0 },
            if active {
                [0.88, 0.74, 0.34, 1.0]
            } else {
                [0.34, 0.36, 0.38, 0.85]
            },
            None,
            &mut tq,
        );
        push_text_line(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            label,
            (tx, tab_y),
            (tab_w, tab_h),
            if active {
                [1.0, 0.95, 0.78, 1.0]
            } else {
                [0.78, 0.80, 0.82, 1.0]
            },
            "center",
            "center",
            false,
            None,
            sink,
        );
        push_button_widget(&mut screen, name, (tx, tab_y), (tab_w, tab_h), tq);
    }

    // 5. Quick Save bar (`save_quick` + next save filename hint / `save_named`).
    let qs_y = tab_y + tab_h + 10.0;
    let qs_h = 34.0;
    let qs_w = 136.0;
    let mut qs_q = Vec::new();
    if !push_sprite_simple(
        &mut screen,
        ui,
        "GFX_button_123x34",
        (inner_x, qs_y),
        (qs_w, qs_h),
        [0.88, 1.10, 0.84, 1.0],
        None,
        sink,
        &mut qs_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (inner_x, qs_y),
            (qs_w, qs_h),
            [0.18, 0.36, 0.20, 0.96],
            None,
            &mut qs_q,
        );
        push_border(
            &mut screen,
            white_tex,
            (inner_x, qs_y),
            (qs_w, qs_h),
            1.5,
            [0.68, 0.72, 0.42, 0.95],
            None,
            &mut qs_q,
        );
    }
    push_text_line(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs"],
        "Quick Save",
        (inner_x, qs_y),
        (qs_w, qs_h),
        [0.98, 0.96, 0.84, 1.0],
        "center",
        "center",
        false,
        None,
        sink,
    );
    push_button_widget(&mut screen, "save_quick", (inner_x, qs_y), (qs_w, qs_h), qs_q);

    let next_name = next_save_filename(&menu.save_dir, tag, date_slug);
    let next_label = next_name
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("save.cwsave");
    if menu.mode == SaveMenuMode::Save {
        let sn_w = 120.0;
        let sn_x = inner_x + inner_w - sn_w;
        let hint_x = inner_x + qs_w + 10.0;
        let hint_w = (sn_x - hint_x - 8.0).max(40.0);
        push_text_line(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            next_label,
            (hint_x, qs_y),
            (hint_w, qs_h),
            [0.74, 0.78, 0.76, 1.0],
            "left",
            "center",
            false,
            Some(rect_to_scissor((hint_x, qs_y, hint_w, qs_h), viewport)),
            sink,
        );
        let mut sn_q = Vec::new();
        if !push_sprite_simple(
            &mut screen,
            ui,
            "GFX_button_123x34",
            (sn_x, qs_y),
            (sn_w, qs_h),
            [1.0; 4],
            None,
            sink,
            &mut sn_q,
        ) {
            push_rect(
                &mut screen,
                white_tex,
                (sn_x, qs_y),
                (sn_w, qs_h),
                [0.20, 0.24, 0.28, 0.96],
                None,
                &mut sn_q,
            );
            push_border(
                &mut screen,
                white_tex,
                (sn_x, qs_y),
                (sn_w, qs_h),
                1.0,
                [0.48, 0.52, 0.56, 0.9],
                None,
                &mut sn_q,
            );
        }
        let sn_text = if menu.selected.is_some() { "Overwrite" } else { "Save New" };
        push_text_line(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            sn_text,
            (sn_x, qs_y),
            (sn_w, qs_h),
            [0.94, 0.94, 0.92, 1.0],
            "center",
            "center",
            false,
            None,
            sink,
        );
        push_button_widget(&mut screen, "save_named", (sn_x, qs_y), (sn_w, qs_h), sn_q);
    } else {
        let hint_x = inner_x + qs_w + 10.0;
        let hint_w = (inner_w - qs_w - 10.0).max(40.0);
        push_text_line(
            &mut screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &format!("Next quick save: {next_label}"),
            (hint_x, qs_y),
            (hint_w, qs_h),
            [0.72, 0.76, 0.74, 1.0],
            "left",
            "center",
            false,
            Some(rect_to_scissor((hint_x, qs_y, hint_w, qs_h), viewport)),
            sink,
        );
    }

    // 6. Scrollable save slot list (`save_slot:{i}`).
    let list_y = qs_y + qs_h + 10.0;
    let footer_reserve = 82.0;
    let list_h = (py + ph - footer_reserve - list_y).max(96.0);
    let mut list_bg_q = Vec::new();
    push_rect(
        &mut screen,
        white_tex,
        (inner_x, list_y),
        (inner_w, list_h),
        [0.06, 0.08, 0.09, 0.92],
        None,
        &mut list_bg_q,
    );
    push_border(
        &mut screen,
        white_tex,
        (inner_x, list_y),
        (inner_w, list_h),
        1.0,
        [0.35, 0.34, 0.28, 0.92],
        None,
        &mut list_bg_q,
    );

    let row_h = 32.0;
    let row_gap = 4.0;
    let row_stride = row_h + row_gap;
    let max_visible = ((list_h - 8.0) / row_stride).floor().max(1.0) as usize;
    let needs_scroll = menu.entries.len() > max_visible;
    let scroll_bar_w = if needs_scroll { 28.0 } else { 0.0 };
    let row_w = (inner_w - 12.0 - scroll_bar_w).max(80.0);
    let list_clip = rect_to_scissor((inner_x + 4.0, list_y + 4.0, row_w + 4.0, list_h - 8.0), viewport);

    if menu.entries.is_empty() {
        push_text_line(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "No saved games found.",
            (inner_x + 10.0, list_y + 10.0),
            (inner_w - 20.0, list_h - 20.0),
            [0.62, 0.65, 0.68, 1.0],
            "center",
            "center",
            false,
            Some(list_clip),
            sink,
        );
    } else {
        let start_idx = compute_scroll_start(menu.entries.len(), max_visible, menu.selected);
        let end_idx = (start_idx + max_visible).min(menu.entries.len());
        for (vis_pos, idx) in (start_idx..end_idx).enumerate() {
            let entry = &menu.entries[idx];
            let ry = list_y + 6.0 + vis_pos as f32 * row_stride;
            let selected = menu.selected == Some(idx);
            let mut rq = Vec::new();
            let fill = if selected {
                [0.24, 0.26, 0.18, 0.96]
            } else if idx % 2 == 0 {
                [0.11, 0.13, 0.15, 0.92]
            } else {
                [0.09, 0.11, 0.13, 0.92]
            };
            push_rect(
                &mut screen,
                white_tex,
                (inner_x + 6.0, ry),
                (row_w, row_h),
                fill,
                Some(list_clip),
                &mut rq,
            );
            if selected {
                push_border(
                    &mut screen,
                    white_tex,
                    (inner_x + 6.0, ry),
                    (row_w, row_h),
                    1.5,
                    [0.92, 0.76, 0.30, 1.0],
                    Some(list_clip),
                    &mut rq,
                );
            }
            let size_str = format_size_bytes(entry.size_bytes);
            let size_w = 88.0;
            let name_w = (row_w - size_w - 18.0).max(40.0);
            push_text_line(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                &entry.name,
                (inner_x + 14.0, ry),
                (name_w, row_h),
                if selected {
                    [1.0, 0.94, 0.72, 1.0]
                } else {
                    [0.88, 0.90, 0.92, 1.0]
                },
                "left",
                "center",
                false,
                Some(list_clip),
                sink,
            );
            push_text_line(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                &size_str,
                (inner_x + 6.0 + row_w - size_w - 8.0, ry),
                (size_w, row_h),
                [0.72, 0.76, 0.78, 1.0],
                "right",
                "center",
                false,
                Some(list_clip),
                sink,
            );
            push_button_widget(
                &mut screen,
                format!("save_slot:{idx}"),
                (inner_x + 6.0, ry),
                (row_w, row_h),
                rq,
            );
        }

        if needs_scroll {
            let sx = inner_x + inner_w - scroll_bar_w + 2.0;
            let sw = scroll_bar_w - 6.0;
            let sh = 26.0;
            for (name, sy, label) in [
                ("save_scroll_prev", list_y + 6.0, "^"),
                ("save_scroll_next", list_y + list_h - sh - 6.0, "v"),
            ] {
                let mut sq = Vec::new();
                push_rect(&mut screen, white_tex, (sx, sy), (sw, sh), [0.18, 0.20, 0.22, 0.95], None, &mut sq);
                push_border(&mut screen, white_tex, (sx, sy), (sw, sh), 1.0, [0.42, 0.42, 0.44, 0.9], None, &mut sq);
                push_text_line(
                    &mut screen,
                    ui,
                    &["hoi_16mbs", "hoi_18mbs"],
                    label,
                    (sx, sy),
                    (sw, sh),
                    [0.9, 0.9, 0.9, 1.0],
                    "center",
                    "center",
                    false,
                    None,
                    sink,
                );
                push_button_widget(&mut screen, name, (sx, sy), (sw, sh), sq);
            }
        }
    }

    // 7. Status banner + bottom action buttons (`save_load_sel`, `save_del_sel`, `close_button`).
    let status_y = list_y + list_h + 6.0;
    let status_h = 22.0;
    if let Some(msg) = &menu.status_msg {
        if !msg.is_empty() {
            let mut st_q = Vec::new();
            push_rect(
                &mut screen,
                white_tex,
                (inner_x, status_y),
                (inner_w, status_h),
                [0.16, 0.22, 0.14, 0.90],
                None,
                &mut st_q,
            );
            push_text_line(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                msg,
                (inner_x + 8.0, status_y),
                (inner_w - 16.0, status_h),
                [0.96, 0.92, 0.64, 1.0],
                "center",
                "center",
                false,
                None,
                sink,
            );
        }
    }

    let btn_y = py + ph - 46.0;
    let btn_h = 34.0;
    let btn_gap = 10.0;
    let load_w = 152.0;
    let del_w = 108.0;
    let close_w = 108.0;
    let has_sel = menu.selected.and_then(|i| menu.entries.get(i)).is_some();

    // Load Selected
    let mut load_q = Vec::new();
    let load_tint = if has_sel { [0.95, 1.05, 0.95, 1.0] } else { [0.55, 0.55, 0.55, 0.8] };
    if !push_sprite_simple(
        &mut screen,
        ui,
        "GFX_button_148x34",
        (inner_x, btn_y),
        (load_w, btn_h),
        load_tint,
        None,
        sink,
        &mut load_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (inner_x, btn_y),
            (load_w, btn_h),
            if has_sel { [0.18, 0.30, 0.38, 0.96] } else { [0.14, 0.16, 0.18, 0.85] },
            None,
            &mut load_q,
        );
        push_border(
            &mut screen,
            white_tex,
            (inner_x, btn_y),
            (load_w, btn_h),
            1.0,
            if has_sel { [0.58, 0.72, 0.80, 0.95] } else { [0.30, 0.32, 0.34, 0.8] },
            None,
            &mut load_q,
        );
    }
    push_text_line(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs"],
        "Load Selected",
        (inner_x, btn_y),
        (load_w, btn_h),
        if has_sel { [0.96, 0.96, 0.94, 1.0] } else { [0.56, 0.58, 0.60, 1.0] },
        "center",
        "center",
        false,
        None,
        sink,
    );
    push_button_widget(&mut screen, "save_load_sel", (inner_x, btn_y), (load_w, btn_h), load_q);

    // Delete
    let del_x = inner_x + load_w + btn_gap;
    let mut del_q = Vec::new();
    let del_tint = if has_sel { [1.10, 0.78, 0.78, 1.0] } else { [0.55, 0.55, 0.55, 0.8] };
    if !push_sprite_simple(
        &mut screen,
        ui,
        "GFX_button_123x34",
        (del_x, btn_y),
        (del_w, btn_h),
        del_tint,
        None,
        sink,
        &mut del_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (del_x, btn_y),
            (del_w, btn_h),
            if has_sel { [0.38, 0.16, 0.16, 0.96] } else { [0.14, 0.16, 0.18, 0.85] },
            None,
            &mut del_q,
        );
        push_border(
            &mut screen,
            white_tex,
            (del_x, btn_y),
            (del_w, btn_h),
            1.0,
            if has_sel { [0.76, 0.38, 0.38, 0.95] } else { [0.30, 0.32, 0.34, 0.8] },
            None,
            &mut del_q,
        );
    }
    push_text_line(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs"],
        "Delete",
        (del_x, btn_y),
        (del_w, btn_h),
        if has_sel { [1.0, 0.86, 0.86, 1.0] } else { [0.56, 0.58, 0.60, 1.0] },
        "center",
        "center",
        false,
        None,
        sink,
    );
    push_button_widget(&mut screen, "save_del_sel", (del_x, btn_y), (del_w, btn_h), del_q);

    // Close
    let close_x = inner_x + inner_w - close_w;
    let mut cls_q = Vec::new();
    if !push_sprite_simple(
        &mut screen,
        ui,
        "GFX_button_123x34",
        (close_x, btn_y),
        (close_w, btn_h),
        [1.0; 4],
        None,
        sink,
        &mut cls_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (close_x, btn_y),
            (close_w, btn_h),
            [0.20, 0.21, 0.23, 0.95],
            None,
            &mut cls_q,
        );
        push_border(
            &mut screen,
            white_tex,
            (close_x, btn_y),
            (close_w, btn_h),
            1.0,
            [0.45, 0.45, 0.48, 0.9],
            None,
            &mut cls_q,
        );
    }
    push_text_line(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs"],
        "Close",
        (close_x, btn_y),
        (close_w, btn_h),
        [0.92, 0.92, 0.92, 1.0],
        "center",
        "center",
        false,
        None,
        sink,
    );
    push_button_widget(&mut screen, "close_button", (close_x, btn_y), (close_w, btn_h), cls_q);

    screen
}

fn sanitize_slug(input: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_size_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn compute_scroll_start(total: usize, visible: usize, selected: Option<usize>) -> usize {
    if total <= visible {
        return 0;
    }
    let max_start = total - visible;
    match selected {
        Some(sel) if sel >= visible => sel.saturating_sub(visible / 2).min(max_start),
        _ => 0,
    }
}

fn ensure_solid_white(sink: &mut impl TextureSink) -> TexId {
    let key = TexKey::Sprite(SOLID_WHITE_KEY.to_string());
    if let Some((id, _, _)) = sink.get(&key) {
        return id;
    }
    let rgba = Rgba {
        width: 1,
        height: 1,
        data: vec![255, 255, 255, 255],
    };
    sink.upload(key, &rgba).0
}

fn push_rect(
    screen: &mut Screen,
    tex: TexId,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    out_quads: &mut Vec<usize>,
) {
    if size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    out_quads.push(screen.quads.len());
    screen.quads.push(ScreenQuad {
        pos,
        size,
        texture: tex,
        uv: (0.0, 0.0, 1.0, 1.0),
        color,
        desat: 0.0,
        scissor,
    });
}

#[allow(clippy::too_many_arguments)]
fn push_border(
    screen: &mut Screen,
    tex: TexId,
    pos: (f32, f32),
    size: (f32, f32),
    t: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    out_quads: &mut Vec<usize>,
) {
    let (x, y) = pos;
    let (w, h) = size;
    push_rect(screen, tex, (x, y), (w, t), color, scissor, out_quads);
    push_rect(screen, tex, (x, y + h - t), (w, t), color, scissor, out_quads);
    push_rect(screen, tex, (x, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, out_quads);
    push_rect(
        screen,
        tex,
        (x + w - t, y + t),
        (t, (h - 2.0 * t).max(0.0)),
        color,
        scissor,
        out_quads,
    );
}

fn push_button_widget(
    screen: &mut Screen,
    name: impl Into<String>,
    pos: (f32, f32),
    size: (f32, f32),
    quads: Vec<usize>,
) {
    screen.widgets.push(ScreenWidget {
        name: name.into(),
        kind: "buttonType",
        rect: (pos.0, pos.1, size.0, size.1),
        quads,
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: true,
        always_transparent: false,
        no_down_effect: false,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });
}

fn resolve_sprite_tex<'a>(
    ui: &'a Ui,
    sprite_name: &str,
    sink: &mut impl TextureSink,
) -> Option<(&'a SpriteDef, (TexId, u32, u32))> {
    let def = ui.gfx.sprites.get(sprite_name)?;
    let rel = def.texture().or_else(|| def.texture_file1())?;
    let path = normalize_tex_path(&ui.game_dir, rel)?;
    let key = TexKey::Sprite(path.to_string_lossy().into_owned());
    let entry = if let Some(hit) = sink.get(&key) {
        hit
    } else {
        let rgba = decode_image_file(&path)?;
        sink.upload(key, &rgba)
    };
    Some((def, entry))
}

#[allow(clippy::too_many_arguments)]
fn push_sprite_simple(
    screen: &mut Screen,
    ui: &Ui,
    sprite_name: &str,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    out_quads: &mut Vec<usize>,
) -> bool {
    let Some((def, (tex_id, _, _))) = resolve_sprite_tex(ui, sprite_name, sink) else {
        return false;
    };
    let frames = def.no_of_frames();
    let uv = if frames > 1 {
        if def.frame_dir_y() {
            (0.0, 0.0, 1.0, 1.0 / frames as f32)
        } else {
            (0.0, 0.0, 1.0 / frames as f32, 1.0)
        }
    } else {
        (0.0, 0.0, 1.0, 1.0)
    };
    out_quads.push(screen.quads.len());
    screen.quads.push(ScreenQuad {
        pos,
        size,
        texture: tex_id,
        uv,
        color,
        desat: 0.0,
        scissor,
    });
    true
}

#[allow(clippy::too_many_arguments)]
fn push_sprite_panel(
    screen: &mut Screen,
    ui: &Ui,
    sprite_name: &str,
    pos: (f32, f32),
    size: (f32, f32),
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    out_quads: &mut Vec<usize>,
) -> bool {
    let Some((def, tex)) = resolve_sprite_tex(ui, sprite_name, sink) else {
        return false;
    };
    if def.kind != SpriteKind::CorneredTileSprite {
        out_quads.push(screen.quads.len());
        screen.quads.push(ScreenQuad {
            pos,
            size,
            texture: tex.0,
            uv: (0.0, 0.0, 1.0, 1.0),
            color: [1.0; 4],
            desat: 0.0,
            scissor,
        });
        return true;
    }

    let (tex_id, tw_u, th_u) = tex;
    let (tw, th) = (tw_u as f32, th_u as f32);
    let (x, y) = pos;
    let (w, h) = size;
    if tw <= 0.0 || th <= 0.0 || w <= 0.0 || h <= 0.0 {
        return false;
    }
    let (raw_bw, raw_bh) = def.border_size().unwrap_or((tw * 0.5, th * 0.5));
    let bw = raw_bw.max(0.0).min(tw * 0.5).min(w * 0.5);
    let bh = raw_bh.max(0.0).min(th * 0.5).min(h * 0.5);
    let ub = bw / tw;
    let vb = bh / th;
    let ur = (tw - bw) / tw;
    let vb_bot = (th - bh) / th;

    let mut emit = |qx: f32, qy: f32, qw: f32, qh: f32, uv: (f32, f32, f32, f32)| {
        if qw > 0.0 && qh > 0.0 {
            out_quads.push(screen.quads.len());
            screen.quads.push(ScreenQuad {
                pos: (qx, qy),
                size: (qw, qh),
                texture: tex_id,
                uv,
                color: [1.0; 4],
                desat: 0.0,
                scissor,
            });
        }
    };

    if bw > 0.0 && bh > 0.0 {
        emit(x, y, bw, bh, (0.0, 0.0, ub, vb));
        emit(x + w - bw, y, bw, bh, (ur, 0.0, 1.0, vb));
        emit(x, y + h - bh, bw, bh, (0.0, vb_bot, ub, 1.0));
        emit(x + w - bw, y + h - bh, bw, bh, (ur, vb_bot, 1.0, 1.0));
    }
    let iw = (w - 2.0 * bw).max(0.0);
    let ih = (h - 2.0 * bh).max(0.0);
    if iw > 0.5 && bh > 0.0 {
        emit(x + bw, y, iw, bh, (ub, 0.0, ur, vb));
        emit(x + bw, y + h - bh, iw, bh, (ub, vb_bot, ur, 1.0));
    }
    if ih > 0.5 && bw > 0.0 {
        emit(x, y + bh, bw, ih, (0.0, vb, ub, vb_bot));
        emit(x + w - bw, y + bh, bw, ih, (ur, vb, 1.0, vb_bot));
    }
    if iw > 0.5 && ih > 0.5 && def.tiling_center() {
        emit(x + bw, y + bh, iw, ih, (ub, vb, ur, vb_bot));
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn push_text_line(
    screen: &mut Screen,
    ui: &Ui,
    font_candidates: &[&str],
    text: &str,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    align: &str,
    valign: &str,
    word_wrap: bool,
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
) {
    if text.is_empty() || size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    let loaded_pair = font_candidates
        .iter()
        .find_map(|&fname| ui.load_font_uploaded(fname, sink).map(|lf| (fname, lf)));
    let Some((fname, loaded)) = loaded_pair else {
        return;
    };
    let palette = ui.fonts.palette_for(fname);
    let added = emit_text(
        screen, &loaded, &palette, color, text, pos, size.0, size.1, align, valign, word_wrap,
        scissor,
    );
    screen.text_quads += added;
}

#[allow(clippy::too_many_arguments)]
fn emit_text(
    screen: &mut Screen,
    loaded: &LoadedFont,
    palette: &cw_ui::fonts::Palette,
    base: [f32; 4],
    text: &str,
    origin: (f32, f32),
    max_w: f32,
    max_h: f32,
    align: &str,
    valign: &str,
    word_wrap: bool,
    scissor: Option<[u32; 4]>,
) -> usize {
    let font = &loaded.font;
    let lh = font.line_height().max(1) as f32;
    let space_adv = font
        .glyph(' ')
        .map(|(_, g)| g.xadvance as f32)
        .unwrap_or((lh / 3.0).max(1.0));

    type StyledChar = (char, [f32; 4], usize);
    let mut lines: Vec<Vec<StyledChar>> = Vec::new();
    let mut cur: Vec<StyledChar> = Vec::new();
    let mut cur_w = 0.0f32;
    let mut word: Vec<StyledChar> = Vec::new();
    let mut word_w = 0.0f32;
    let mut pending_sp: Option<(StyledChar, f32)> = None;

    let flush = |lines: &mut Vec<Vec<StyledChar>>,
                 cur: &mut Vec<StyledChar>,
                 cur_w: &mut f32,
                 word: &mut Vec<StyledChar>,
                 word_w: &mut f32,
                 pending_sp: &mut Option<(StyledChar, f32)>| {
        if word.is_empty() {
            return;
        }
        let sp_w = pending_sp.as_ref().map(|(_, w)| *w).unwrap_or(0.0);
        if word_wrap && !cur.is_empty() && (*cur_w + sp_w + *word_w) > max_w {
            lines.push(std::mem::take(cur));
            *cur_w = 0.0;
            *pending_sp = None;
        } else if let Some((sc, w)) = pending_sp.take() {
            cur.push(sc);
            *cur_w += w;
        }
        cur.append(word);
        *cur_w += *word_w;
        *word_w = 0.0;
    };

    for run in styled_runs(text) {
        let col = run
            .color
            .and_then(|k| palette.get(&k))
            .map(|rgb| [rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0, base[3]])
            .unwrap_or(base);
        for ch in run.text.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w, &mut pending_sp);
                pending_sp = None;
                lines.push(std::mem::take(&mut cur));
                cur_w = 0.0;
            } else if ch == ' ' {
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w, &mut pending_sp);
                let (si, adv) = font
                    .glyph(' ')
                    .map(|(s, g)| (s, g.xadvance as f32))
                    .unwrap_or((usize::MAX, space_adv));
                pending_sp = Some(((' ', col, si), adv));
            } else {
                let (si, adv) = font
                    .glyph(ch)
                    .map(|(s, g)| (s, g.xadvance as f32))
                    .unwrap_or((usize::MAX, space_adv));
                word.push((ch, col, si));
                word_w += adv;
            }
        }
    }
    flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w, &mut pending_sp);
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }

    let max_lines = ((max_h / lh).floor() as usize).max(1);
    lines.truncate(max_lines);
    let total_h = lines.len() as f32 * lh;
    let y_off = match valign {
        "center" => ((max_h - total_h) * 0.5).max(0.0),
        "bottom" => (max_h - total_h).max(0.0),
        _ => 0.0,
    };

    let mut added = 0usize;
    for (li, line) in lines.iter().enumerate() {
        let lw: f32 = line
            .iter()
            .map(|&(ch, _, si)| {
                if si != usize::MAX {
                    font.sources[si]
                        .glyph(ch as u32)
                        .map(|g| g.xadvance as f32)
                        .unwrap_or(space_adv)
                } else {
                    space_adv
                }
            })
            .sum();
        let start_x = match align {
            "center" => origin.0 + (max_w - lw).max(0.0) * 0.5,
            "right" => origin.0 + (max_w - lw).max(0.0),
            _ => origin.0,
        };
        let line_y = origin.1 + y_off + li as f32 * lh;
        let mut pen = start_x;
        for &(ch, col, si) in line {
            let Some(g) = (si != usize::MAX)
                .then(|| font.sources[si].glyph(ch as u32))
                .flatten()
            else {
                pen += space_adv;
                continue;
            };
            if g.w > 0 && g.h > 0 {
                if let Some(&(tex_id, pw_u, ph_u)) =
                    loaded.page_tex.get(si).and_then(|sp| sp.get(g.page as usize))
                {
                    let (pw, ph) = (pw_u as f32, ph_u as f32);
                    if pw > 0.0 && ph > 0.0 {
                        added += 1;
                        screen.quads.push(ScreenQuad {
                            pos: (pen + g.xoffset as f32, line_y + g.yoffset as f32),
                            size: (g.w as f32, g.h as f32),
                            texture: tex_id,
                            uv: (
                                g.x as f32 / pw,
                                g.y as f32 / ph,
                                (g.x + g.w) as f32 / pw,
                                (g.y + g.h) as f32 / ph,
                            ),
                            color: col,
                            desat: 0.0,
                            scissor,
                        });
                    }
                }
            }
            pen += g.xadvance as f32;
        }
    }
    added
}

fn rect_to_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32)) -> [u32; 4] {
    let vp_w = viewport.0.max(0.0).floor() as u32;
    let vp_h = viewport.1.max(0.0).floor() as u32;
    let x0 = rect.0.floor().clamp(0.0, vp_w as f32) as u32;
    let y0 = rect.1.floor().clamp(0.0, vp_h as f32) as u32;
    let x1 = (rect.0 + rect.2.max(0.0)).ceil().clamp(0.0, vp_w as f32) as u32;
    let y1 = (rect.1 + rect.3.max(0.0)).ceil().clamp(0.0, vp_h as f32) as u32;
    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::time::Duration;

    struct DummySink {
        map: HashMap<TexKey, (TexId, u32, u32)>,
        next: usize,
    }

    impl DummySink {
        fn new() -> Self {
            Self {
                map: HashMap::new(),
                next: 1,
            }
        }
    }

    impl TextureSink for DummySink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.map.get(key).copied()
        }
        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            let entry = (TexId(self.next), rgba.width, rgba.height);
            self.next += 1;
            self.map.insert(key, entry);
            entry
        }
    }

    #[test]
    fn default_save_dir_is_non_empty_and_ends_with_saves() {
        let dir = default_save_dir();
        assert_eq!(dir.file_name().and_then(|s| s.to_str()), Some("saves"));
    }

    #[test]
    fn scan_saves_filters_extension_and_sorts_newest_first() {
        let dir = std::env::temp_dir().join(format!("cw_save_scan_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let older = dir.join("GER_1936_01_01.cwsave");
        let newer = dir.join("SOV_1939_08_14.cwsave");
        let ignored = dir.join("notes.txt");

        std::fs::write(&older, b"old-save-data").unwrap();
        std::fs::write(&ignored, b"ignore me").unwrap();
        // Ensure distinct mtime between files on filesystems with 1s granularity.
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(&newer, b"newer-save-data-longer").unwrap();

        let entries = scan_saves(&dir);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "SOV_1939_08_14");
        assert_eq!(entries[0].path, newer);
        assert_eq!(entries[0].size_bytes, 22);
        assert_eq!(entries[1].name, "GER_1936_01_01");
        assert_eq!(entries[1].path, older);
        assert_eq!(entries[1].size_bytes, 13);
        assert!(entries[0].modified_secs >= entries[1].modified_secs);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_save_filename_sanitizes_and_increments() {
        let dir = std::env::temp_dir().join(format!("cw_save_next_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let p1 = next_save_filename(&dir, "GER", "1936.01.01");
        assert_eq!(p1, dir.join("GER_1936_01_01.cwsave"));
        std::fs::write(&p1, b"a").unwrap();

        let p2 = next_save_filename(&dir, "GER", "1936_01_01");
        assert_eq!(p2, dir.join("GER_1936_01_01_2.cwsave"));
        std::fs::write(&p2, b"b").unwrap();

        let p3 = next_save_filename(&dir, "GER", "1936_01_01");
        assert_eq!(p3, dir.join("GER_1936_01_01_3.cwsave"));

        let fallback = next_save_filename(&dir, "", "///");
        assert_eq!(fallback, dir.join("UNK_save.cwsave"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_menu_click_routing() {
        let dir = std::env::temp_dir().join(format!("cw_save_click_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let slot0_path = dir.join("GER_1936_01_01.cwsave");
        let slot1_path = dir.join("ENG_1936_06_01.cwsave");

        let mut menu = SaveMenuState {
            mode: SaveMenuMode::Save,
            save_dir: dir.clone(),
            entries: vec![
                SaveSlotEntry {
                    name: "GER_1936_01_01".to_string(),
                    path: slot0_path.clone(),
                    modified_secs: 200,
                    size_bytes: 4096,
                },
                SaveSlotEntry {
                    name: "ENG_1936_06_01".to_string(),
                    path: slot1_path.clone(),
                    modified_secs: 100,
                    size_bytes: 2048,
                },
            ],
            selected: None,
            status_msg: None,
            scroll_y: 0.0,
        };

        // Load/Delete without selection shows status and emits None.
        assert_eq!(
            handle_save_menu_click("save_load_sel", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::None
        );
        assert!(menu.status_msg.is_some());

        // Direct per-row delete (`save_del_idx:{i}`) works even without selection.
        assert_eq!(
            handle_save_menu_click("save_del_idx:0", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::DeleteFile(slot0_path.clone())
        );
        assert_eq!(
            handle_save_menu_click("save_del_idx:99", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::None
        );

        // Select slot 1, then load & delete.
        assert_eq!(
            handle_save_menu_click("save_slot:1", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::None
        );
        assert_eq!(menu.selected, Some(1));
        assert_eq!(
            handle_save_menu_click("save_load_sel", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::LoadFile(slot1_path.clone())
        );
        assert_eq!(
            handle_save_menu_click("save_del_sel", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::DeleteFile(slot1_path.clone())
        );
        assert_eq!(
            handle_save_menu_click("save_named", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::SaveNamed(slot1_path)
        );

        // Quick save uses `next_save_filename`.
        assert_eq!(
            handle_save_menu_click("save_quick", &mut menu, "FRA", "1936_02_01"),
            SaveMenuAction::QuickSave(dir.join("FRA_1936_02_01.cwsave"))
        );

        // Mode toggles & close.
        assert_eq!(
            handle_save_menu_click("save_mode_load", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::SwitchMode(SaveMenuMode::Load)
        );
        assert_eq!(menu.mode, SaveMenuMode::Load);
        assert_eq!(
            handle_save_menu_click("save_mode_save", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::SwitchMode(SaveMenuMode::Save)
        );
        assert_eq!(menu.mode, SaveMenuMode::Save);
        assert_eq!(
            handle_save_menu_click("close_button", &mut menu, "GER", "1936_01_01"),
            SaveMenuAction::Close
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_save_menu_screen_emits_expected_widgets() {
        let tmp = std::env::temp_dir().join(format!("cw_save_ui_test_{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let ui = Ui::load(&tmp).expect("empty Ui::load");
        let menu = SaveMenuState {
            mode: SaveMenuMode::Save,
            save_dir: tmp.clone(),
            entries: vec![SaveSlotEntry {
                name: "GER_1936_01_01".to_string(),
                path: tmp.join("GER_1936_01_01.cwsave"),
                modified_secs: 1000,
                size_bytes: 15_360,
            }],
            selected: Some(0),
            status_msg: Some("Saved GER_1936_01_01.cwsave".to_string()),
            scroll_y: 0.0,
        };
        let mut sink = DummySink::new();
        let screen = build_save_menu_screen(&ui, &menu, "GER", "1936_01_01", (1280.0, 720.0), &mut sink);

        assert!(screen.dirty);
        assert!(!screen.quads.is_empty());
        for expected in [
            "save_mode_save",
            "save_mode_load",
            "save_quick",
            "save_named",
            "save_slot:0",
            "save_load_sel",
            "save_del_sel",
            "close_button",
        ] {
            assert!(
                screen.widgets.iter().any(|w| w.name == expected && w.is_button),
                "missing button {expected}"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn save_menu_state_open_refresh_and_scroll() {
        let dir = std::env::temp_dir().join(format!("cw_save_open_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut menu = SaveMenuState::open(SaveMenuMode::Load, dir.clone());
        assert!(menu.entries.is_empty());
        assert_eq!(menu.selected, None);

        for i in 0..10 {
            std::fs::write(dir.join(format!("slot_{i:02}.cwsave")), b"cwsave").unwrap();
        }
        menu.refresh();
        assert_eq!(menu.entries.len(), 10);
        assert_eq!(menu.selected, Some(0));

        handle_save_menu_click("save_scroll_next", &mut menu, "GER", "1936_01_01");
        assert_eq!(menu.selected, Some(1));
        handle_save_menu_click("save_scroll_prev", &mut menu, "GER", "1936_01_01");
        assert_eq!(menu.selected, Some(0));

        let ui = Ui::load(&dir).expect("empty Ui::load");
        let mut sink = DummySink::new();
        let screen = build_save_menu_screen(&ui, &menu, "GER", "1936_01_01", (1280.0, 720.0), &mut sink);
        assert!(screen.widgets.iter().any(|w| w.name == "save_scroll_next" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "save_scroll_prev" && w.is_button));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_gui_ingamemenu_save_and_load_stamp_savegame_items() {
        let Some(dir) = std::env::var_os("HOI4_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            return;
        };
        let ui = Ui::load(&dir).expect("Ui::load");
        assert!(ui.gui.windows.contains_key("ingamemenu_save"));
        assert!(ui.gui.windows.contains_key("ingamemenu_load"));
        assert!(ui.gui.windows.contains_key("savegame_item"));

        let entries = vec![
            SaveSlotEntry {
                name: "GER_1936_01_01".to_string(),
                path: PathBuf::from("/tmp/GER_1936_01_01.cwsave"),
                modified_secs: 2000,
                size_bytes: 24_576,
            },
            SaveSlotEntry {
                name: "SOV_1939_08_14".to_string(),
                path: PathBuf::from("/tmp/SOV_1939_08_14.cwsave"),
                modified_secs: 1000,
                size_bytes: 12_288,
            },
        ];

        // 1. Save mode (`ingamemenu_save`)
        let save_menu = SaveMenuState {
            mode: SaveMenuMode::Save,
            save_dir: PathBuf::from("/tmp"),
            entries: entries.clone(),
            selected: Some(1),
            status_msg: None,
            scroll_y: 0.0,
        };
        let mut save_sink = DummySink::new();
        let save_screen = build_save_menu_screen(
            &ui,
            &save_menu,
            "GER",
            "1936_01_01",
            (1280.0, 720.0),
            &mut save_sink,
        );
        assert!(save_screen.dirty);
        assert!(save_screen.text_quads > 10);
        assert!(
            !save_sink
                .map
                .contains_key(&TexKey::Sprite(SOLID_WHITE_KEY.to_string())),
            "real .gui ingamemenu_save must never upload synthetic solid white fallback"
        );
        assert!(save_screen.widgets.iter().any(|w| w.name == "ingamemenu_save"));
        for expected in [
            "save_mode_load",
            "save_mode_save",
            "save_quick",
            "close_button",
            "save_slot:0",
            "save_slot:1",
            "save_del_idx:0",
            "save_del_idx:1",
        ] {
            assert!(
                save_screen
                    .widgets
                    .iter()
                    .any(|w| w.action_key() == expected && w.is_button),
                "ingamemenu_save missing clickable action {expected}"
            );
        }
        let sel_slot = save_screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "save_slot:1")
            .expect("selected save_slot:1");
        assert_eq!(sel_slot.frame, 1, "selected savegame_item should use frame 1");
        assert!(
            !save_screen.widgets.iter().any(|w| matches!(
                w.name.as_str(),
                "cloud_file" | "ironman_icon" | "tutorial_icon" | "missing_dlc_sign"
            )),
            "clutter icons inside savegame_item must be hidden"
        );

        // 2. Load mode (`ingamemenu_load`)
        let load_menu = SaveMenuState {
            mode: SaveMenuMode::Load,
            save_dir: PathBuf::from("/tmp"),
            entries,
            selected: Some(0),
            status_msg: Some("Ready to load".to_string()),
            scroll_y: 0.0,
        };
        let mut load_sink = DummySink::new();
        let load_screen = build_save_menu_screen(
            &ui,
            &load_menu,
            "GER",
            "1936_01_01",
            (1280.0, 720.0),
            &mut load_sink,
        );
        assert!(load_screen.text_quads > 10);
        assert!(
            !load_sink
                .map
                .contains_key(&TexKey::Sprite(SOLID_WHITE_KEY.to_string())),
            "real .gui ingamemenu_load must never upload synthetic solid white fallback"
        );
        assert!(load_screen.widgets.iter().any(|w| w.name == "ingamemenu_load"));
        for expected in [
            "save_mode_load",
            "save_mode_save",
            "save_load_sel",
            "close_button",
            "save_slot:0",
            "save_slot:1",
            "save_del_idx:0",
            "save_del_idx:1",
        ] {
            assert!(
                load_screen
                    .widgets
                    .iter()
                    .any(|w| w.action_key() == expected && w.is_button),
                "ingamemenu_load missing clickable action {expected}"
            );
        }
    }
}




