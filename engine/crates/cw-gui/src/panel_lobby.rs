//! Bookmark & Country Selection Lobby overlay over the live 3D map.
//!
//! Parses shipped `common/bookmarks/*.txt` via `cw_parser::text::parse`,
//! renders the authentic shipped Clausewitz `frontendgamesetupview` +
//! `gamesetup_interesting_countries_window` + `country_entry` `.gui` templates
//! via [`Screen::load_with_bindings`] and [`Screen::stamp_template`], and routes
//! widget clicks into [`LobbyAction`].

use crate::screens::{
    GridEntrySpec, GuiBindings, LoadedFont, Screen, ScreenQuad, ScreenWidget, TexId, TexKey,
    TextureSink, Ui, UiViewState,
};
use crate::ui_bind::{build_flag_rgba, decode_image_file, normalize_tex_path};
use cw_parser::{Doc, Format};
use cw_ui::loc::styled_runs;
use cw_ui::{Rgba, SpriteDef, SpriteKind};
use std::path::Path;

const SOLID_WHITE_KEY: &str = "__cwgui_solid_white__";
const FLAG_SPRITE_MEDIUM: &str = "GFX_shield_medium";
const DEFAULT_FLAG_OVERLAY: &str = "gfx/interface/flag_overlay.dds";
const DEFAULT_FLAG_MASK: &str = "gfx/interface/shield_medium_mask.tga";

/// One scenario bookmark parsed from `common/bookmarks/*.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkDef {
    pub id: String,
    pub name: String,
    pub desc: String,
    pub date: String,
    pub picture: String,
    pub majors: Vec<BookmarkCountry>,
}

/// One major country card inside a [`BookmarkDef`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkCountry {
    pub tag: String,
    pub history: String,
    pub ideology: String,
    pub ideas: Vec<String>,
    pub focuses: Vec<String>,
}

/// Live UI state for the country-selection lobby overlay.
#[derive(Clone, Debug)]
pub struct LobbyState {
    pub active: bool,
    pub bookmarks: Vec<BookmarkDef>,
    pub bookmark_idx: usize,
    pub selected_tag: String,
    pub show_countries: bool,
}

impl LobbyState {
    /// Create an active lobby state initialized from `bookmarks`.
    pub fn new(bookmarks: Vec<BookmarkDef>) -> Self {
        let selected_tag = bookmarks
            .first()
            .and_then(|bm| {
                bm.majors
                    .iter()
                    .find(|c| c.tag == "GER")
                    .or_else(|| bm.majors.first())
                    .map(|c| c.tag.clone())
            })
            .unwrap_or_else(|| "GER".to_string());
        Self {
            active: true,
            bookmarks,
            bookmark_idx: 0,
            selected_tag,
            show_countries: true,
        }
    }

    /// Return the currently selected bookmark, clamping out-of-range indices.
    pub fn current_bookmark(&self) -> Option<&BookmarkDef> {
        self.bookmarks
            .get(self.bookmark_idx)
            .or_else(|| self.bookmarks.first())
    }

    /// The selected major country inside the current bookmark, if any.
    #[allow(dead_code)]
    pub fn selected_country(&self) -> Option<&BookmarkCountry> {
        let tag = &self.selected_tag;
        self.current_bookmark()?
            .majors
            .iter()
            .find(|c| c.tag.eq_ignore_ascii_case(tag))
    }

    /// Everything the game needs to start a campaign from the current lobby
    /// selection: the player tag, the bookmark's historical date and the full
    /// scenario definition (majors, their history file, ideas and focuses).
    ///
    /// `main.rs` currently consumes only `tag`/`date`; to start from the
    /// bookmark's historical world state it must also apply `bookmark`'s
    /// majors to the world and reset the persistent history runner's clock
    /// (see `MapView::runner_mut`) before the first hourly tick.
    pub fn start_request(&self) -> LobbyStart {
        let tag = if self.selected_tag.is_empty() {
            self.current_bookmark()
                .and_then(|bm| bm.majors.first().map(|c| c.tag.clone()))
                .unwrap_or_else(|| "GER".to_string())
        } else {
            self.selected_tag.clone()
        };
        let bookmark = self.current_bookmark().cloned();
        let date = bookmark
            .as_ref()
            .map(|bm| bm.date.clone())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "1936.1.1.12".to_string());
        let country = bookmark.as_ref().and_then(|bm| {
            bm.majors
                .iter()
                .find(|c| c.tag.eq_ignore_ascii_case(&tag))
                .cloned()
        });
        LobbyStart {
            tag,
            date,
            bookmark,
            country,
        }
    }

    /// Keep the selected country valid after switching to bookmark `idx`:
    /// if the current tag is absent from the new bookmark, select its first major.
    fn select_bookmark(&mut self, idx: usize) {
        if idx >= self.bookmarks.len() {
            return;
        }
        self.bookmark_idx = idx;
        let bm = &self.bookmarks[idx];
        let valid = bm
            .majors
            .iter()
            .any(|c| c.tag.eq_ignore_ascii_case(&self.selected_tag));
        if !valid {
            if let Some(first) = bm.majors.first() {
                self.selected_tag = first.tag.clone();
            }
        }
    }
}

/// Snapshot of the lobby's current start selection (see [`LobbyState::start_request`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LobbyStart {
    pub tag: String,
    pub date: String,
    pub bookmark: Option<BookmarkDef>,
    pub country: Option<BookmarkCountry>,
}

/// Action produced by clicking a widget in the lobby overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LobbyAction {
    None,
    SelectBookmark(usize),
    SelectCountry(String),
    StartGame { tag: String, date: String },
    Close,
}

/// Load and sort all bookmarks from `<game_dir>/common/bookmarks/*.txt`.
///
/// Falls back to built-in 1936 Gathering Storm & 1939 Blitzkrieg definitions
/// when the directory is missing or contains no valid bookmark files.
pub fn load_bookmarks(game_dir: &Path) -> Vec<BookmarkDef> {
    let dir = game_dir.join("common").join("bookmarks");
    let mut files = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("txt"))
                    .unwrap_or(false)
            {
                files.push(p);
            }
        }
    }
    files.sort();

    let mut out = Vec::new();
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("bookmark")
            .to_string();
        out.extend(parse_bookmarks_bytes(&id, &bytes));
    }

    if out.is_empty() {
        return default_bookmarks();
    }

    out.sort_by(|a, b| {
        parse_date_tuple(&a.date)
            .cmp(&parse_date_tuple(&b.date))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Parse one Clausewitz bookmark script into zero or more [`BookmarkDef`]s.
pub fn parse_bookmarks_bytes(default_id: &str, bytes: &[u8]) -> Vec<BookmarkDef> {
    let Ok(parsed) = cw_parser::text::parse(bytes, 0) else {
        return Vec::new();
    };
    let doc = Doc {
        path: default_id.to_string(),
        data: bytes.to_vec(),
        nodes: parsed.nodes,
        strkeys: parsed.strkeys,
        binkeys: Vec::new(),
        fmt: Format::Text,
        start: 0,
        tokens: cw_tokens::Tokens::default(),
    };

    let mut defs = Vec::new();
    for top in doc.members_ro(doc.root()) {
        let Some(tk) = top.key else { continue };
        if !tk.eq_ignore_ascii_case("bookmarks") || !doc.is_container(top.idx) {
            continue;
        }
        for bm in doc.members_ro(top.idx) {
            let Some(bk) = bm.key else { continue };
            if !bk.eq_ignore_ascii_case("bookmark") || !doc.is_container(bm.idx) {
                continue;
            }
            if let Some(def) = parse_single_bookmark(&doc, bm.idx, default_id) {
                defs.push(def);
            }
        }
    }
    defs
}

fn parse_single_bookmark(doc: &Doc, idx: u32, default_id: &str) -> Option<BookmarkDef> {
    let mut name = String::new();
    let mut desc = String::new();
    let mut date = String::new();
    let mut picture = String::new();
    let mut majors: Vec<BookmarkCountry> = Vec::new();

    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        if k.eq_ignore_ascii_case("name") {
            name = owned_scalar(doc, m.idx);
        } else if k.eq_ignore_ascii_case("desc") {
            desc = owned_scalar(doc, m.idx);
        } else if k.eq_ignore_ascii_case("date") {
            date = owned_scalar(doc, m.idx);
        } else if k.eq_ignore_ascii_case("picture") {
            picture = owned_scalar(doc, m.idx);
        } else if doc.is_container(m.idx) && is_country_tag(k) {
            if let Some(country) = parse_bookmark_country(doc, m.idx, k) {
                if !majors.iter().any(|c| c.tag == country.tag) {
                    majors.push(country);
                }
            }
        }
    }

    if name.is_empty() && date.is_empty() {
        return None;
    }
    let id = if !default_id.is_empty() {
        default_id.to_string()
    } else {
        name.to_ascii_lowercase()
    };
    Some(BookmarkDef {
        id,
        name,
        desc,
        date,
        picture,
        majors,
    })
}

fn parse_bookmark_country(doc: &Doc, idx: u32, tag: &str) -> Option<BookmarkCountry> {
    let mut is_minor = false;
    let mut history = String::new();
    let mut ideology = String::new();
    let mut ideas = Vec::new();
    let mut focuses = Vec::new();

    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        if k.eq_ignore_ascii_case("minor") {
            is_minor = doc.val_bool(m.idx).unwrap_or(false);
        } else if k.eq_ignore_ascii_case("history") {
            history = owned_scalar(doc, m.idx);
        } else if k.eq_ignore_ascii_case("ideology") {
            ideology = owned_scalar(doc, m.idx);
        } else if k.eq_ignore_ascii_case("ideas") && doc.is_container(m.idx) {
            for elem in doc.members_ro(m.idx) {
                if elem.key.is_none() {
                    let s = owned_scalar(doc, elem.idx);
                    if !s.is_empty() {
                        ideas.push(s);
                    }
                }
            }
        } else if k.eq_ignore_ascii_case("focuses") && doc.is_container(m.idx) {
            for elem in doc.members_ro(m.idx) {
                if elem.key.is_none() {
                    let s = owned_scalar(doc, elem.idx);
                    if !s.is_empty() {
                        focuses.push(s);
                    }
                }
            }
        }
    }

    if is_minor {
        return None;
    }

    Some(BookmarkCountry {
        tag: tag.to_ascii_uppercase(),
        history,
        ideology,
        ideas,
        focuses,
    })
}

fn owned_scalar(doc: &Doc, idx: u32) -> String {
    doc.val_str(idx)
        .map(str::to_owned)
        .unwrap_or_else(|| doc.plain(idx))
}

fn is_country_tag(k: &str) -> bool {
    k.len() == 3 && k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn parse_date_tuple(date: &str) -> (u32, u32, u32, u32) {
    let mut parts = date.split('.').map(|p| p.trim().parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn default_bookmarks() -> Vec<BookmarkDef> {
    let majors_1936 = [
        ("FRA", "FRA_GATHERING_STORM_DESC", "democratic"),
        ("USA", "USA_GATHERING_STORM_DESC", "democratic"),
        ("ENG", "ENG_GATHERING_STORM_DESC", "democratic"),
        ("GER", "GER_GATHERING_STORM_DESC", "fascism"),
        ("ITA", "ITA_GATHERING_STORM_DESC", "fascism"),
        ("JAP", "JAP_GATHERING_STORM_DESC", "neutrality"),
        ("SOV", "SOV_GATHERING_STORM_DESC", "communism"),
    ]
    .into_iter()
    .map(|(tag, history, ideology)| BookmarkCountry {
        tag: tag.to_string(),
        history: history.to_string(),
        ideology: ideology.to_string(),
        ideas: Vec::new(),
        focuses: Vec::new(),
    })
    .collect();

    let majors_1939 = [
        ("FRA", "FRA_BLITZKRIEG_DESC", "democratic"),
        ("USA", "USA_BLITZKRIEG_DESC", "democratic"),
        ("ENG", "ENG_BLITZKRIEG_DESC", "democratic"),
        ("GER", "GER_BLITZKRIEG_DESC", "fascism"),
        ("ITA", "ITA_BLITZKRIEG_DESC", "fascism"),
        ("JAP", "JAP_BLITZKRIEG_DESC", "fascism"),
        ("SOV", "SOV_BLITZKRIEG_DESC", "communism"),
    ]
    .into_iter()
    .map(|(tag, history, ideology)| BookmarkCountry {
        tag: tag.to_string(),
        history: history.to_string(),
        ideology: ideology.to_string(),
        ideas: Vec::new(),
        focuses: Vec::new(),
    })
    .collect();

    vec![
        BookmarkDef {
            id: "the_gathering_storm".to_string(),
            name: "GATHERING_STORM_NAME".to_string(),
            desc: "GATHERING_STORM_DESC".to_string(),
            date: "1936.1.1.12".to_string(),
            picture: "GFX_select_date_1936".to_string(),
            majors: majors_1936,
        },
        BookmarkDef {
            id: "blitzkrieg".to_string(),
            name: "BLITZKRIEG_NAME".to_string(),
            desc: "BLITZKRIEG_DESC".to_string(),
            date: "1939.8.14.12".to_string(),
            picture: "GFX_select_date_1939".to_string(),
            majors: majors_1939,
        },
    ]
}

/// Route a widget click inside the lobby screen into a [`LobbyAction`].
pub fn handle_lobby_click(widget_name: &str, lobby: &mut LobbyState) -> LobbyAction {
    if let Some(idx_str) = widget_name.strip_prefix("lobby_bm:") {
        if let Ok(idx) = idx_str.parse::<usize>() {
            if idx < lobby.bookmarks.len() {
                lobby.select_bookmark(idx);
                return LobbyAction::SelectBookmark(idx);
            }
        }
        return LobbyAction::None;
    }

    if let Some(tag) = widget_name.strip_prefix("lobby_tag:") {
        let tag = tag.trim();
        if !tag.is_empty() {
            lobby.selected_tag = tag.to_string();
            return LobbyAction::SelectCountry(lobby.selected_tag.clone());
        }
        return LobbyAction::None;
    }

    match widget_name {
        "lobby_cycle_bm" => {
            if lobby.bookmarks.is_empty() {
                return LobbyAction::None;
            }
            let next = (lobby.bookmark_idx + 1) % lobby.bookmarks.len();
            lobby.select_bookmark(next);
            LobbyAction::SelectBookmark(next)
        }
        "lobby_toggle_countries" => {
            lobby.show_countries = !lobby.show_countries;
            LobbyAction::SelectCountry(lobby.selected_tag.clone())
        }
        "lobby_play" => {
            let start = lobby.start_request();
            lobby.active = false;
            LobbyAction::StartGame {
                tag: start.tag,
                date: start.date,
            }
        }
        "lobby_close" | "close_button" => {
            lobby.active = false;
            LobbyAction::Close
        }
        _ => LobbyAction::None,
    }
}

/// Build the HOI4 country selection lobby overlay [`Screen`].
///
/// When shipped `.gui` templates are loaded (`"frontendgamesetupview"`), renders
/// the authentic Clausewitz lobby bars (`frontendgamesetupview`) plus the
/// centered major-power picker (`gamesetup_interesting_countries_window` +
/// `country_entry`) with zero homebrew boxes. Falls back to the lightweight
/// synthetic overlay only when `ui.gui.windows` lacks `"frontendgamesetupview"`
/// (e.g. headless unit tests with an empty `Ui`).
///
/// Clicks outside the lobby panels pass through to the live 3D map.
pub fn build_lobby_screen(
    ui: &Ui,
    lobby: &LobbyState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    if ui.gui.windows.contains_key("frontendgamesetupview") {
        if let Some(screen) = build_shipped_lobby_screen(ui, lobby, viewport, sink) {
            return screen;
        }
    }
    build_synthetic_lobby_screen(ui, lobby, viewport, sink)
}

fn build_shipped_lobby_screen(
    ui: &Ui,
    lobby: &LobbyState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Option<Screen> {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let vp_rect = (0.0, 0.0, vw, vh);

    let active_bm = lobby.current_bookmark();
    let majors: &[BookmarkCountry] = active_bm.map(|b| b.majors.as_slice()).unwrap_or(&[]);
    let sel_country = majors
        .iter()
        .find(|c| c.tag.eq_ignore_ascii_case(&lobby.selected_tag));
    let sel_ideology = sel_country
        .map(|c| c.ideology.as_str())
        .unwrap_or("neutrality");
    let sel_name = localized_country_name(ui, &lobby.selected_tag, sel_ideology);
    let sel_ideology_label = localized_ideology(ui, sel_ideology);
    let bm_title = active_bm
        .map(|b| localized_bookmark_name(ui, b))
        .unwrap_or_else(|| "Gathering Storm".to_string());
    let bm_date = active_bm
        .map(|b| b.date.as_str())
        .filter(|d| !d.is_empty())
        .unwrap_or("1936.1.1.12");
    let bm_year = bm_date.split('.').next().unwrap_or("1936");

    let view_state = UiViewState {
        player_tag: lobby.selected_tag.clone(),
        country_name: sel_name.clone(),
        ruling_ideology: sel_ideology.to_string(),
        ..UiViewState::default()
    };

    // 1. Real shipped `frontendgamesetupview` (top scenario/flag bar + bottom Start/Back bar).
    let mut fg = GuiBindings::default();
    // `top/scenario_window`:
    fg.texts.insert("name".to_string(), bm_title.clone());
    fg.texts.insert("date".to_string(), bm_date.to_string());
    fg.click_ids
        .insert("scenario_button".to_string(), "lobby_cycle_bm".to_string());
    fg.tooltips.insert(
        "scenario_button".to_string(),
        (
            bm_title.clone(),
            vec![
                format!("Scenario date: {bm_date}"),
                "Click to cycle scenario bookmark.".to_string(),
            ],
        ),
    );
    fg.hidden.insert("mapmode_button_1_s".to_string());
    fg.hidden.insert("mapmode_button_2_s".to_string());

    // `top`:
    fg.flags.insert(
        "player_shield".to_string(),
        (lobby.selected_tag.clone(), sel_ideology.to_string()),
    );
    fg.texts
        .insert("selected_nation_label".to_string(), sel_name.clone());
    fg.click_ids.insert(
        "interesting_countries_button".to_string(),
        "lobby_toggle_countries".to_string(),
    );
    for h in [
        "randomize_country_button",
        "observer_button",
        "observer_button_overlay",
        "extended_country_button",
    ] {
        fg.hidden.insert(h.to_string());
    }

    // `bottom`:
    fg.click_ids
        .insert("play_button".to_string(), "lobby_play".to_string());
    fg.click_ids
        .insert("back_button".to_string(), "lobby_close".to_string());
    for h in [
        "play_button_ready",
        "play_button_checkbox",
        "enabled_achievement_icons",
        "load_button",
        "options_button",
    ] {
        fg.hidden.insert(h.to_string());
    }

    let mut screen =
        Screen::load_with_bindings(ui, "frontendgamesetupview", vp_rect, &view_state, &fg, sink)
            .ok()?;

    // 2. Centered `gamesetup_interesting_countries_window` with 7 real `country_entry` cards.
    if lobby.show_countries
        && ui
            .gui
            .windows
            .contains_key("gamesetup_interesting_countries_window")
    {
        let mut ic = GuiBindings::default();
        for h in [
            "countries_medium",
            "countries_mini",
            "minor_country_leader",
            "minor_portrait_overlay",
        ] {
            ic.hidden.insert(h.to_string());
        }

        let mut country_entries = Vec::with_capacity(majors.len());
        for mc in majors {
            let selected = mc.tag.eq_ignore_ascii_case(&lobby.selected_tag);
            let cname = localized_country_name(ui, &mc.tag, &mc.ideology);
            let cid = format!("lobby_tag:{}", mc.tag);
            let tip = (
                cname.clone(),
                vec![localized_ideology(ui, &mc.ideology)],
            );

            let mut entry = GuiBindings::default();
            entry.flags.insert(
                "country_flag".to_string(),
                (mc.tag.clone(), mc.ideology.clone()),
            );
            entry.texts.insert("country_name".to_string(), cname);
            entry.click_ids.insert("country".to_string(), cid.clone());
            entry
                .click_ids
                .insert("country_leader".to_string(), cid.clone());
            entry
                .frames
                .insert("country".to_string(), if selected { 1 } else { 0 });
            entry.tooltips.insert("country".to_string(), tip.clone());

            if let Some(portrait) = major_leader_sprite(&mc.tag, bm_year) {
                if resolve_sprite_tex(ui, portrait, sink).is_some() {
                    entry
                        .sprites
                        .insert("country_leader".to_string(), portrait.to_string());
                }
            }

            if selected {
                entry.click_ids.insert("country_shine".to_string(), cid);
                entry.tooltips.insert("country_shine".to_string(), tip);
            } else {
                entry.hidden.insert("country_shine".to_string());
            }

            country_entries.push(GridEntrySpec {
                template: "country_entry".to_string(),
                pos_override: None,
                bindings: entry,
            });
        }
        ic.grid_items
            .insert("countries_grid".to_string(), country_entries);

        // Details pane bindings.
        ic.texts.insert("nation_title".to_string(), sel_name);
        ic.texts.insert(
            "history".to_string(),
            selected_country_brief(ui, active_bm, sel_country),
        );
        ic.texts
            .insert("ideology".to_string(), sel_ideology_label.clone());
        ic.texts.insert(
            "leader".to_string(),
            major_leader_name(&lobby.selected_tag, bm_year).to_string(),
        );
        ic.texts
            .insert("government".to_string(), sel_ideology_label);
        ic.texts.insert(
            "elections".to_string(),
            localized_elections(ui, sel_ideology),
        );
        ic.texts.insert(
            "party".to_string(),
            localized_party_name(ui, &lobby.selected_tag, sel_ideology),
        );
        ic.frames.insert(
            "pol_faction_icon".to_string(),
            ideology_faction_frame(sel_ideology),
        );
        ic.click_ids
            .insert("select_button".to_string(), "lobby_play".to_string());
        ic.click_ids
            .insert("back_button".to_string(), "lobby_close".to_string());

        let ic_quad_start = screen.quads.len();
        screen.stamp_template(
            ui,
            "gamesetup_interesting_countries_window",
            vp_rect,
            None,
            &view_state,
            &ic,
            sink,
        );
        // `gamesetup_interesting_countries_window` and its `countries` container declare
        // `clipping = no` with `countries.size.height = 120`, while each `country_entry`
        // extends to ~280px (portrait, shield at y=188, name at y=247). Clear the
        // gridbox's implicit 120px scissor so the full major cards render unclipped.
        for q in &mut screen.quads[ic_quad_start..] {
            q.scissor = None;
        }
    }

    Some(screen)
}

fn build_synthetic_lobby_screen(
    ui: &Ui,
    lobby: &LobbyState,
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
    let pw = (vw - 80.0).clamp(580.0, 860.0).min(vw);
    let ph = (vh - 96.0).clamp(430.0, 560.0).min(vh);
    let px = ((vw - pw) * 0.5).max(0.0);
    let py = ((vh - ph) * 0.5).max(0.0);
    let pad = 20.0;
    let inner_x = px + pad;
    let inner_w = (pw - pad * 2.0).max(100.0);

    let white_tex = ensure_solid_white(sink);

    // 1. Panel background (GFX_tiled_plain_bg 9-slice, or dark olive-slate fallback).
    let mut bg_quads = Vec::new();
    if !push_sprite_panel(
        &mut screen,
        ui,
        "GFX_tiled_plain_bg",
        (px, py),
        (pw, ph),
        None,
        sink,
        &mut bg_quads,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (px, py),
            (pw, ph),
            [0.10, 0.12, 0.13, 0.95],
            None,
            &mut bg_quads,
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
        &mut bg_quads,
    );
    screen.widgets.push(ScreenWidget {
        name: "lobby_bg".to_string(),
        kind: "background",
        rect: (px, py, pw, ph),
        quads: bg_quads,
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

    // 2. Header bar + top-right close button.
    let header_h = 40.0;
    let mut hdr_q = Vec::new();
    push_rect(
        &mut screen,
        white_tex,
        (px + 2.0, py + 2.0),
        (pw - 4.0, header_h),
        [0.06, 0.08, 0.09, 0.85],
        None,
        &mut hdr_q,
    );
    push_text_line(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20b", "hoi_18mbs", "hoi_16mbs"],
        "SELECT SCENARIO & COUNTRY",
        (inner_x, py + 8.0),
        (inner_w - 40.0, 28.0),
        [0.92, 0.86, 0.68, 1.0],
        "center",
        "center",
        false,
        None,
        sink,
    );

    let close_sz = 28.0;
    let close_pos = (px + pw - close_sz - 8.0, py + 8.0);
    let mut close_q = Vec::new();
    let has_close_sprite = push_sprite_simple(
        &mut screen,
        ui,
        "GFX_closebutton",
        close_pos,
        (close_sz, close_sz),
        [1.0; 4],
        None,
        sink,
        &mut close_q,
    );
    if !has_close_sprite {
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
    push_button_widget(&mut screen, "lobby_close", close_pos, (close_sz, close_sz), close_q);

    // 3. Bookmark tabs row (`lobby_bm:{i}`).
    let tab_y = py + header_h + 12.0;
    let tab_h = 36.0;
    let tab_gap = 10.0;
    let bm_count = lobby.bookmarks.len().max(1);
    let tab_w = ((inner_w - tab_gap * (bm_count as f32 - 1.0)) / bm_count as f32).max(120.0);
    for (i, bm) in lobby.bookmarks.iter().enumerate() {
        let tx = inner_x + i as f32 * (tab_w + tab_gap);
        let active = i == lobby.bookmark_idx;
        let mut tq = Vec::new();
        let tint = if active {
            [1.15, 1.08, 0.90, 1.0]
        } else {
            [0.72, 0.74, 0.76, 0.92]
        };
        if !push_sprite_simple(
            &mut screen,
            ui,
            "GFX_button_221x34",
            (tx, tab_y),
            (tab_w, tab_h),
            tint,
            None,
            sink,
            &mut tq,
        ) {
            let fill = if active {
                [0.24, 0.27, 0.22, 0.98]
            } else {
                [0.13, 0.15, 0.17, 0.92]
            };
            push_rect(&mut screen, white_tex, (tx, tab_y), (tab_w, tab_h), fill, None, &mut tq);
        }
        let border_col = if active {
            [0.88, 0.74, 0.34, 1.0]
        } else {
            [0.32, 0.34, 0.36, 0.85]
        };
        push_border(&mut screen, white_tex, (tx, tab_y), (tab_w, tab_h), if active { 2.0 } else { 1.0 }, border_col, None, &mut tq);
        let label = bookmark_tab_label(ui, bm);
        push_text_line(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            &label,
            (tx + 6.0, tab_y + 2.0),
            (tab_w - 12.0, tab_h - 4.0),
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
        push_button_widget(&mut screen, format!("lobby_bm:{i}"), (tx, tab_y), (tab_w, tab_h), tq);
    }

    // 4. Major country flag cards (`lobby_tag:{TAG}`).
    let cards_y = tab_y + tab_h + 14.0;
    let cards_h = 104.0;
    let active_bm = lobby.current_bookmark();
    let majors: &[BookmarkCountry] = active_bm.map(|b| b.majors.as_slice()).unwrap_or(&[]);
    if !majors.is_empty() {
        let card_gap = 8.0;
        let card_w =
            ((inner_w - card_gap * (majors.len() as f32 - 1.0)) / majors.len() as f32).max(64.0);
        for (i, c) in majors.iter().enumerate() {
            let cx = inner_x + i as f32 * (card_w + card_gap);
            let selected = c.tag.eq_ignore_ascii_case(&lobby.selected_tag);
            let mut cq = Vec::new();
            let card_bg = if selected {
                [0.24, 0.25, 0.18, 0.98]
            } else {
                [0.12, 0.14, 0.16, 0.92]
            };
            push_rect(&mut screen, white_tex, (cx, cards_y), (card_w, cards_h), card_bg, None, &mut cq);
            let frame_col = if selected {
                [0.95, 0.79, 0.30, 1.0]
            } else {
                [0.34, 0.36, 0.38, 0.9]
            };
            push_border(
                &mut screen,
                white_tex,
                (cx, cards_y),
                (card_w, cards_h),
                if selected { 2.5 } else { 1.0 },
                frame_col,
                None,
                &mut cq,
            );

            // Real medium flag via `build_flag_rgba` (or ideology-colored fallback).
            let flag_w = (card_w - 16.0).clamp(44.0, 82.0);
            let flag_h = (flag_w * 0.634).min(52.0);
            let flag_x = cx + (card_w - flag_w) * 0.5;
            let flag_y = cards_y + 10.0;
            if let Some((fid, _, _)) = resolve_medium_flag(ui, &c.tag, &c.ideology, sink) {
                cq.push(screen.quads.len());
                screen.quads.push(ScreenQuad {
                    pos: (flag_x, flag_y),
                    size: (flag_w, flag_h),
                    texture: fid,
                    uv: (0.0, 0.0, 1.0, 1.0),
                    color: [1.0; 4],
                    desat: 0.0,
                    scissor: None,
                });
            } else {
                push_rect(
                    &mut screen,
                    white_tex,
                    (flag_x, flag_y),
                    (flag_w, flag_h),
                    ideology_tint(&c.ideology),
                    None,
                    &mut cq,
                );
            }

            let cname = localized_country_name(ui, &c.tag, &c.ideology);
            let label_y = flag_y + flag_h + 6.0;
            let label_h = (cards_y + cards_h - label_y - 4.0).max(16.0);
            let clip = rect_to_scissor((cx + 3.0, label_y, card_w - 6.0, label_h), viewport);
            push_text_line(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                &cname,
                (cx + 4.0, label_y),
                (card_w - 8.0, label_h),
                if selected {
                    [1.0, 0.94, 0.72, 1.0]
                } else {
                    [0.86, 0.88, 0.90, 1.0]
                },
                "center",
                "center",
                true,
                Some(clip),
                sink,
            );
            push_button_widget(
                &mut screen,
                format!("lobby_tag:{}", c.tag),
                (cx, cards_y),
                (card_w, cards_h),
                cq,
            );
        }
    }

    // 5. Selected country brief box.
    let brief_y = cards_y + cards_h + 14.0;
    let footer_h = 84.0;
    let brief_h = (py + ph - footer_h - brief_y).max(96.0);
    let mut bq = Vec::new();
    push_rect(
        &mut screen,
        white_tex,
        (inner_x, brief_y),
        (inner_w, brief_h),
        [0.07, 0.09, 0.10, 0.88],
        None,
        &mut bq,
    );
    push_border(
        &mut screen,
        white_tex,
        (inner_x, brief_y),
        (inner_w, brief_h),
        1.0,
        [0.36, 0.34, 0.26, 0.9],
        None,
        &mut bq,
    );

    let sel_country = active_bm.and_then(|bm| {
        bm.majors
            .iter()
            .find(|c| c.tag.eq_ignore_ascii_case(&lobby.selected_tag))
    });
    let sel_ideology = sel_country
        .map(|c| c.ideology.as_str())
        .unwrap_or("neutrality");
    let sel_name = localized_country_name(ui, &lobby.selected_tag, sel_ideology);
    let sel_ideology_label = localized_ideology(ui, sel_ideology);
    let date_label = active_bm.map(|b| format_short_date(&b.date)).unwrap_or_default();
    let heading = if date_label.is_empty() {
        format!("{sel_name}  ({sel_ideology_label})")
    } else {
        format!("{sel_name}  —  {sel_ideology_label}  ·  {date_label}")
    };
    push_text_line(
        &mut screen,
        ui,
        &["hoi_20b", "hoi_18mbs", "hoi_16mbs"],
        &heading,
        (inner_x + 12.0, brief_y + 8.0),
        (inner_w - 24.0, 26.0),
        [0.96, 0.86, 0.54, 1.0],
        "left",
        "center",
        false,
        None,
        sink,
    );

    let summary = selected_country_brief(ui, active_bm, sel_country);
    let body_y = brief_y + 38.0;
    let body_h = (brief_h - 46.0).max(24.0);
    let body_clip = rect_to_scissor((inner_x + 10.0, body_y, inner_w - 20.0, body_h), viewport);
    push_text_line(
        &mut screen,
        ui,
        &["hoi_16mbs", "hoi_18mbs"],
        &summary,
        (inner_x + 12.0, body_y),
        (inner_w - 24.0, body_h),
        [0.86, 0.87, 0.88, 1.0],
        "left",
        "top",
        true,
        Some(body_clip),
        sink,
    );

    // 6. Map-click tip + bottom Cancel / PLAY buttons.
    let tip_y = py + ph - footer_h + 6.0;
    push_text_line(
        &mut screen,
        ui,
        &["hoi_16mbs", "hoi_18mbs"],
        "Tip: You can also click any country on the map!",
        (inner_x, tip_y),
        (inner_w, 22.0),
        [0.76, 0.80, 0.72, 1.0],
        "center",
        "center",
        false,
        None,
        sink,
    );

    let btn_y = py + ph - 50.0;
    let cancel_w = 132.0;
    let cancel_h = 36.0;
    let mut cancel_q = Vec::new();
    if !push_sprite_simple(
        &mut screen,
        ui,
        "GFX_button_123x34",
        (inner_x, btn_y),
        (cancel_w, cancel_h),
        [1.0; 4],
        None,
        sink,
        &mut cancel_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (inner_x, btn_y),
            (cancel_w, cancel_h),
            [0.20, 0.21, 0.23, 0.95],
            None,
            &mut cancel_q,
        );
        push_border(
            &mut screen,
            white_tex,
            (inner_x, btn_y),
            (cancel_w, cancel_h),
            1.0,
            [0.45, 0.45, 0.48, 0.9],
            None,
            &mut cancel_q,
        );
    }
    push_text_line(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs"],
        "Cancel",
        (inner_x, btn_y),
        (cancel_w, cancel_h),
        [0.92, 0.92, 0.92, 1.0],
        "center",
        "center",
        false,
        None,
        sink,
    );
    push_button_widget(
        &mut screen,
        "lobby_close",
        (inner_x, btn_y),
        (cancel_w, cancel_h),
        cancel_q,
    );

    let play_w = 216.0;
    let play_h = 38.0;
    let play_x = inner_x + inner_w - play_w;
    let mut play_q = Vec::new();
    if !push_sprite_simple(
        &mut screen,
        ui,
        "GFX_button_221x34",
        (play_x, btn_y - 1.0),
        (play_w, play_h),
        [0.85, 1.12, 0.80, 1.0],
        None,
        sink,
        &mut play_q,
    ) {
        push_rect(
            &mut screen,
            white_tex,
            (play_x, btn_y - 1.0),
            (play_w, play_h),
            [0.18, 0.40, 0.20, 0.98],
            None,
            &mut play_q,
        );
    }
    push_border(
        &mut screen,
        white_tex,
        (play_x, btn_y - 1.0),
        (play_w, play_h),
        2.0,
        [0.78, 0.72, 0.36, 1.0],
        None,
        &mut play_q,
    );
    push_text_line(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20b", "hoi_18mbs", "hoi_16mbs"],
        "PLAY",
        (play_x, btn_y - 1.0),
        (play_w, play_h),
        [1.0, 0.96, 0.80, 1.0],
        "center",
        "center",
        false,
        None,
        sink,
    );
    push_button_widget(
        &mut screen,
        "lobby_play",
        (play_x, btn_y - 1.0),
        (play_w, play_h),
        play_q,
    );

    screen
}

fn localized_bookmark_name(ui: &Ui, bm: &BookmarkDef) -> String {
    ui.loc
        .get(&bm.name)
        .map(str::to_string)
        .unwrap_or_else(|| match bm.name.as_str() {
            "GATHERING_STORM_NAME" => "Gathering Storm".to_string(),
            "BLITZKRIEG_NAME" => "Blitzkrieg".to_string(),
            other => other.to_string(),
        })
}

fn bookmark_tab_label(ui: &Ui, bm: &BookmarkDef) -> String {
    let year = bm.date.split('.').next().unwrap_or("1936");
    let title = localized_bookmark_name(ui, bm);
    format!("{year} — {title}")
}

fn major_leader_sprite(tag: &str, year: &str) -> Option<&'static str> {
    match tag {
        "GER" => Some("GFX_portrait_GER_adolf_hitler"),
        "ITA" => Some("GFX_portrait_ITA_benito_mussolini"),
        "JAP" => Some("GFX_portrait_JAP_emperor_hirohito"),
        "SOV" => Some("GFX_portrait_SOV_iosif_stalin"),
        "FRA" => Some("GFX_portrait_FRA_edouard_daladier"),
        "ENG" => {
            if year >= "1939" {
                Some("GFX_portrait_ENG_neville_chamberlain")
            } else {
                Some("GFX_portrait_ENG_stanley_baldwin")
            }
        }
        "USA" => Some("GFX_portrait_USA_franklin_delano_roosevelt"),
        _ => None,
    }
}

fn major_leader_name(tag: &str, year: &str) -> &'static str {
    match tag {
        "GER" => "Adolf Hitler",
        "ITA" => "Benito Mussolini",
        "JAP" => "Hirohito",
        "SOV" => "Joseph Stalin",
        "FRA" => "Édouard Daladier",
        "ENG" => {
            if year >= "1939" {
                "Neville Chamberlain"
            } else {
                "Stanley Baldwin"
            }
        }
        "USA" => "Franklin Delano Roosevelt",
        _ => "—",
    }
}

fn localized_party_name(ui: &Ui, tag: &str, ideology: &str) -> String {
    if !tag.is_empty() && !ideology.is_empty() {
        let key = format!("{tag}_{ideology}_party");
        if let Some(s) = ui.loc.get(&key) {
            return s.to_string();
        }
    }
    localized_ideology(ui, ideology)
}

fn localized_elections(ui: &Ui, ideology: &str) -> String {
    if ideology == "democratic" {
        ui.loc
            .get("YES")
            .map(str::to_string)
            .unwrap_or_else(|| "Yes".to_string())
    } else {
        ui.loc
            .get("NO")
            .map(str::to_string)
            .unwrap_or_else(|| "No".to_string())
    }
}

fn ideology_faction_frame(ideology: &str) -> u32 {
    match ideology {
        "democratic" => 0,
        "communism" => 1,
        "fascism" => 2,
        _ => 3,
    }
}

fn localized_country_name(ui: &Ui, tag: &str, ideology: &str) -> String {
    if tag.is_empty() {
        return "Select Country".to_string();
    }
    if !ideology.is_empty() {
        let key = format!("{tag}_{ideology}");
        if let Some(s) = ui.loc.get(&key) {
            return s.to_string();
        }
    }
    if let Some(s) = ui.loc.get(tag) {
        return s.to_string();
    }
    tag.to_string()
}

fn localized_ideology(ui: &Ui, ideology: &str) -> String {
    if ideology.is_empty() {
        return "Non-Aligned".to_string();
    }
    if let Some(s) = ui.loc.get(ideology) {
        return s.to_string();
    }
    let mut chars = ideology.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn selected_country_brief(
    ui: &Ui,
    bm: Option<&BookmarkDef>,
    country: Option<&BookmarkCountry>,
) -> String {
    if let Some(c) = country {
        if !c.history.is_empty() {
            if let Some(s) = ui.loc.get(&c.history) {
                return s.to_string();
            }
        }
    }
    if let Some(bm) = bm {
        if !bm.desc.is_empty() {
            if let Some(s) = ui.loc.get(&bm.desc) {
                return s.to_string();
            }
        }
    }
    if let Some(c) = country {
        return format!("Lead {} ({}) into the coming global conflict.", c.tag, c.ideology);
    }
    "Choose a nation from the major powers above or click any country directly on the map."
        .to_string()
}

fn format_short_date(date: &str) -> String {
    let mut parts = date.split('.');
    let Some(y) = parts.next() else {
        return String::new();
    };
    let Some(m) = parts.next() else {
        return y.to_string();
    };
    let Some(d) = parts.next() else {
        return format!("{y}.{m}");
    };
    format!("{y}.{m}.{d}")
}

fn ideology_tint(ideology: &str) -> [f32; 4] {
    match ideology {
        "democratic" => [0.22, 0.42, 0.78, 1.0],
        "fascism" => [0.68, 0.40, 0.16, 1.0],
        "communism" => [0.74, 0.18, 0.18, 1.0],
        _ => [0.46, 0.48, 0.50, 1.0],
    }
}

fn resolve_medium_flag(
    ui: &Ui,
    tag: &str,
    ideology: &str,
    sink: &mut impl TextureSink,
) -> Option<(TexId, u32, u32)> {
    let key = TexKey::Flag(FLAG_SPRITE_MEDIUM.to_string(), format!("{tag}_{ideology}"));
    if let Some(hit) = sink.get(&key) {
        return Some(hit);
    }
    let def = ui.gfx.sprites.get(FLAG_SPRITE_MEDIUM);
    let overlay = def
        .and_then(|d| d.texture_file1())
        .unwrap_or(DEFAULT_FLAG_OVERLAY);
    let mask = def
        .and_then(|d| d.texture_file2())
        .unwrap_or(DEFAULT_FLAG_MASK);
    let rgba = build_flag_rgba(&ui.game_dir, overlay, mask, tag, ideology)?;
    Some(sink.upload(key, &rgba))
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
    fn parse_synthetic_bookmarks_filters_minors_dupes_and_sorts() {
        let dir = std::env::temp_dir().join(format!("cw_lobby_bm_test_{}", std::process::id()));
        let bm_dir = dir.join("common/bookmarks");
        std::fs::create_dir_all(&bm_dir).unwrap();

        std::fs::write(
            bm_dir.join("blitzkrieg.txt"),
            r#"
            bookmarks = {
                bookmark = {
                    name = "BLITZKRIEG_NAME"
                    desc = "BLITZKRIEG_DESC"
                    date = 1939.8.14.12
                    picture = "GFX_select_date_1939"
                    GER = {
                        history = GER_BLITZKRIEG_DESC
                        ideology = fascism
                        ideas = { GER_mefo }
                        focuses = { GER_war }
                    }
                    "---" = { history = "OTHER_DESC" }
                    "POL" = { minor = yes history = "POL_DESC" ideology = neutrality }
                    effect = { randomize_weather = 12345 }
                }
            }
            "#,
        )
        .unwrap();

        std::fs::write(
            bm_dir.join("the_gathering_storm.txt"),
            r#"
            bookmarks = {
                bookmark = {
                    name = "GATHERING_STORM_NAME"
                    desc = "GATHERING_STORM_DESC"
                    date = 1936.1.1.12
                    picture = "GFX_select_date_1936"
                    "FRA" = {
                        history = "FRA_GATHERING_STORM_DESC"
                        ideology = democratic
                        available = { NOT = { has_dlc = "La Resistance" } }
                        ideas = { FRA_victors_of_wwi }
                        focuses = { FRA_france_leads }
                    }
                    "FRA" = {
                        history = "FRA_GATHERING_STORM_DESC"
                        ideology = democratic
                        available = { has_dlc = "La Resistance" }
                        ideas = { FRA_victors_of_wwi }
                        focuses = { FRA_je_suis_la_deluge }
                    }
                    GER = {
                        history = "GER_GATHERING_STORM_DESC"
                        ideology = fascism
                        ideas = { GER_mefo_bills }
                        focuses = { GER_rhineland }
                    }
                    "CAN" = {
                        minor = yes
                        history = "CAN_DESC"
                        ideology = democratic
                    }
                }
            }
            "#,
        )
        .unwrap();

        let bms = load_bookmarks(&dir);
        assert_eq!(bms.len(), 2);
        // Sorted by date: 1936 before 1939.
        assert_eq!(bms[0].id, "the_gathering_storm");
        assert_eq!(bms[0].date, "1936.1.1.12");
        assert_eq!(bms[0].majors.len(), 2);
        assert_eq!(bms[0].majors[0].tag, "FRA");
        assert_eq!(bms[0].majors[0].ideas, vec!["FRA_victors_of_wwi"]);
        assert_eq!(bms[0].majors[0].focuses, vec!["FRA_france_leads"]);
        assert_eq!(bms[0].majors[1].tag, "GER");

        assert_eq!(bms[1].id, "blitzkrieg");
        assert_eq!(bms[1].date, "1939.8.14.12");
        assert_eq!(bms[1].majors.len(), 1);
        assert_eq!(bms[1].majors[0].tag, "GER");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_bookmarks_missing_dir_returns_safe_defaults() {
        let missing = std::env::temp_dir().join("cw_lobby_nonexistent_dir_xyz");
        let bms = load_bookmarks(&missing);
        assert_eq!(bms.len(), 2);
        assert_eq!(bms[0].date, "1936.1.1.12");
        assert_eq!(bms[1].date, "1939.8.14.12");
        assert_eq!(bms[0].majors.len(), 7);
    }

    #[test]
    fn start_request_carries_bookmark_world_state_and_validates_country() {
        let bm = |id: &str, date: &str, tags: &[&str]| BookmarkDef {
            id: id.into(),
            name: id.into(),
            desc: String::new(),
            date: date.into(),
            picture: String::new(),
            majors: tags
                .iter()
                .map(|t| BookmarkCountry {
                    tag: (*t).into(),
                    history: format!("{t}_HIST"),
                    ideology: "neutrality".into(),
                    ideas: Vec::new(),
                    focuses: Vec::new(),
                })
                .collect(),
        };
        let mut lobby = LobbyState::new(vec![
            bm("a", "1936.1.1.12", &["GER", "FRA"]),
            bm("b", "1939.8.14.12", &["SOV", "ENG"]),
        ]);
        lobby.selected_tag = "FRA".into();
        let start = lobby.start_request();
        assert_eq!(start.tag, "FRA");
        assert_eq!(start.date, "1936.1.1.12");
        assert_eq!(start.bookmark.as_ref().map(|b| b.id.as_str()), Some("a"));
        assert_eq!(start.country.as_ref().map(|c| c.history.as_str()), Some("FRA_HIST"));

        // Switching to a bookmark without FRA re-selects its first major.
        lobby.select_bookmark(1);
        assert_eq!(lobby.selected_tag, "SOV");
        assert_eq!(lobby.start_request().date, "1939.8.14.12");
    }

    #[test]
    fn load_real_hoi4_bookmarks_if_available() {
        let Ok(dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let path = Path::new(&dir);
        if !path.join("common/bookmarks").is_dir() {
            return;
        }
        let bms = load_bookmarks(path);
        assert!(bms.len() >= 2, "expected 1936 and 1939 bookmarks");
        assert!(bms[0].date.starts_with("1936."), "first={}", bms[0].date);
        assert!(bms[1].date.starts_with("1939."), "second={}", bms[1].date);
        assert_eq!(bms[0].majors.len(), 7);
        assert_eq!(bms[1].majors.len(), 7);
        assert!(bms[0].majors.iter().any(|c| c.tag == "GER"));
        assert!(bms[0].majors.iter().any(|c| c.tag == "SOV"));
    }

    #[test]
    fn lobby_click_routing() {
        let mut lobby = LobbyState::new(default_bookmarks());
        assert!(lobby.active);
        assert_eq!(lobby.bookmark_idx, 0);
        assert_eq!(lobby.selected_tag, "GER");

        assert_eq!(
            handle_lobby_click("lobby_bm:1", &mut lobby),
            LobbyAction::SelectBookmark(1)
        );
        assert_eq!(lobby.bookmark_idx, 1);
        assert_eq!(handle_lobby_click("lobby_bm:99", &mut lobby), LobbyAction::None);

        // `lobby_cycle_bm` cycles 1 -> 0 -> 1 cleanly.
        assert_eq!(
            handle_lobby_click("lobby_cycle_bm", &mut lobby),
            LobbyAction::SelectBookmark(0)
        );
        assert_eq!(lobby.bookmark_idx, 0);
        assert_eq!(
            handle_lobby_click("lobby_cycle_bm", &mut lobby),
            LobbyAction::SelectBookmark(1)
        );
        assert_eq!(lobby.bookmark_idx, 1);

        // `lobby_toggle_countries` toggles `show_countries`.
        assert!(lobby.show_countries);
        assert_eq!(
            handle_lobby_click("lobby_toggle_countries", &mut lobby),
            LobbyAction::SelectCountry("GER".to_string())
        );
        assert!(!lobby.show_countries);
        assert_eq!(
            handle_lobby_click("lobby_toggle_countries", &mut lobby),
            LobbyAction::SelectCountry("GER".to_string())
        );
        assert!(lobby.show_countries);

        assert_eq!(
            handle_lobby_click("lobby_tag:SOV", &mut lobby),
            LobbyAction::SelectCountry("SOV".to_string())
        );
        assert_eq!(lobby.selected_tag, "SOV");

        assert_eq!(
            handle_lobby_click("lobby_play", &mut lobby),
            LobbyAction::StartGame {
                tag: "SOV".to_string(),
                date: "1939.8.14.12".to_string(),
            }
        );
        assert!(!lobby.active);

        lobby.active = true;
        assert_eq!(handle_lobby_click("lobby_close", &mut lobby), LobbyAction::Close);
        assert!(!lobby.active);
        assert_eq!(handle_lobby_click("unrelated", &mut lobby), LobbyAction::None);
    }

    #[test]
    fn build_lobby_screen_widgets_and_map_passthrough() {
        let tmp = std::env::temp_dir().join(format!("cw_lobby_ui_test_{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let ui = Ui::load(&tmp).expect("empty Ui::load");
        let lobby = LobbyState::new(default_bookmarks());
        let mut sink = DummySink::new();
        let screen = build_lobby_screen(&ui, &lobby, (1280.0, 720.0), &mut sink);

        assert!(screen.dirty);
        assert!(!screen.quads.is_empty());
        assert!(screen.widgets.iter().any(|w| w.name == "lobby_bm:0" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "lobby_bm:1" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "lobby_tag:GER" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "lobby_play" && w.is_button));
        assert!(screen.widgets.iter().any(|w| w.name == "lobby_close" && w.is_button));

        // Clicking outside the centered modal passes through to the 3D map.
        assert!(screen.widget_at(5.0, 5.0).is_none());
        // Clicking the PLAY button hits `lobby_play`.
        let play = screen.widgets.iter().find(|w| w.name == "lobby_play").unwrap();
        let hit = screen
            .button_at(play.rect.0 + play.rect.2 * 0.5, play.rect.1 + play.rect.3 * 0.5)
            .expect("play button hit");
        assert_eq!(screen.widgets[hit].name, "lobby_play");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn build_shipped_hoi4_lobby_screen_if_available() {
        let Ok(dir) = std::env::var("HOI4_DIR") else {
            return;
        };
        let path = Path::new(&dir);
        if !path.join("interface/frontendgamesetupview.gui").is_file() {
            return;
        }
        let ui = Ui::load(path).expect("real HOI4 Ui::load");
        assert!(ui.gui.windows.contains_key("frontendgamesetupview"));
        assert!(ui.gui.windows.contains_key("gamesetup_interesting_countries_window"));
        assert!(ui.gui.windows.contains_key("country_entry"));

        let bms = load_bookmarks(path);
        let mut lobby = LobbyState::new(bms);
        let mut sink = DummySink::new();
        let screen = build_lobby_screen(&ui, &lobby, (1600.0, 900.0), &mut sink);

        // ZERO HOMEBREW UI: no synthetic solid-white or `__white_1x1__` cards!
        assert!(
            !sink.map.contains_key(&TexKey::Sprite(SOLID_WHITE_KEY.to_string())),
            "shipped lobby must not upload synthetic solid-white boxes"
        );
        assert!(
            !sink.map.contains_key(&TexKey::Sprite("__white_1x1__".to_string())),
            "shipped lobby must not upload __white_1x1__ cards"
        );
        assert!(screen.quads.len() > 20, "expected real shipped quads");
        assert!(screen.text_quads > 20, "expected BMFont glyph quads");

        // `frontendgamesetupview` top + bottom bindings.
        assert!(screen.widgets.iter().any(|w| {
            w.name == "scenario_button" && w.action_key() == "lobby_cycle_bm" && w.is_button
        }));
        assert!(screen.widgets.iter().any(|w| {
            w.name == "play_button" && w.action_key() == "lobby_play" && w.is_button
        }));
        assert!(screen.widgets.iter().any(|w| {
            w.name == "back_button" && w.action_key() == "lobby_close" && w.is_button
        }));
        assert!(screen.widgets.iter().any(|w| {
            w.name == "interesting_countries_button"
                && w.action_key() == "lobby_toggle_countries"
                && w.is_button
        }));
        assert!(screen.widgets.iter().any(|w| w.name == "player_shield"));
        assert!(screen.widgets.iter().any(|w| w.name == "selected_nation_label"));

        // Hidden distractions must not appear.
        for hidden in [
            "play_button_ready",
            "play_button_checkbox",
            "enabled_achievement_icons",
            "countries_medium",
            "countries_mini",
            "minor_country_leader",
            "mapmode_button_1_s",
            "mapmode_button_2_s",
        ] {
            assert!(
                !screen.widgets.iter().any(|w| w.name == hidden),
                "widget `{hidden}` should be hidden"
            );
        }

        // `gamesetup_interesting_countries_window` + all 7 `country_entry` cards.
        assert!(screen.widgets.iter().any(|w| w.name == "nation_title"));
        assert!(screen.widgets.iter().any(|w| w.name == "history"));
        assert!(screen.widgets.iter().any(|w| w.name == "ideology"));
        assert!(screen.widgets.iter().any(|w| {
            w.name == "select_button" && w.action_key() == "lobby_play" && w.is_button
        }));
        for tag in ["GER", "ITA", "JAP", "SOV", "FRA", "ENG", "USA"] {
            let expected = format!("lobby_tag:{tag}");
            assert!(
                screen
                    .widgets
                    .iter()
                    .any(|w| w.name == "country" && w.action_key() == expected && w.is_button),
                "missing major country_entry button for {tag}"
            );
        }

        // The shipped `country_entry` template no longer carries a
        // `country_shine` element (it is absent from interface/*.gui in
        // this install), so selection is expressed by the `country`
        // button's active frame: exactly one major card is selected and
        // it is the default one (GER).
        let selected: Vec<&ScreenWidget> = screen
            .widgets
            .iter()
            .filter(|w| w.name == "country" && w.frame == 1)
            .collect();
        assert_eq!(selected.len(), 1, "exactly one selected major");
        assert_eq!(selected[0].action_key(), "lobby_tag:GER");
        // If an interface ever ships the shine element again, it must
        // still appear at most once, on the selected major.
        let shines: Vec<&ScreenWidget> = screen
            .widgets
            .iter()
            .filter(|w| w.name == "country_shine")
            .collect();
        assert!(shines.len() <= 1, "at most one country_shine");
        if let Some(s) = shines.first() {
            assert_eq!(s.action_key(), "lobby_tag:GER");
        }

        // All 7 major cards carry real flags & leader portraits and are not clipped to 120px.
        let flags_with_quads = screen
            .widgets
            .iter()
            .filter(|w| w.name == "country_flag" && !w.quads.is_empty())
            .count();
        assert_eq!(flags_with_quads, 7, "expected 7 rendered major country_flag shields");
        let leaders_with_quads = screen
            .widgets
            .iter()
            .filter(|w| w.name == "country_leader" && !w.quads.is_empty())
            .count();
        assert_eq!(leaders_with_quads, 7, "expected 7 rendered major leader portraits");
        let player_shield = screen
            .widgets
            .iter()
            .find(|w| w.name == "player_shield")
            .unwrap();
        assert!(!player_shield.quads.is_empty(), "player_shield must render a real flag");
        assert!(
            screen.quads.iter().all(|q| q.scissor.is_none()),
            "gamesetup_interesting_countries_window cards must not be clipped by 120px grid scissor"
        );

        // Clicks outside the lobby bars & card window pass through to the 3D map.
        assert!(
            screen.widget_at(50.0, 450.0).is_none(),
            "left margin outside gamesetup_interesting_countries_window must pass through to map"
        );
        let screen_720 = build_lobby_screen(&ui, &lobby, (1280.0, 720.0), &mut sink);
        assert!(
            screen_720.widget_at(5.0, 360.0).is_none(),
            "left margin at 1280x720 must pass through to map"
        );

        // Clicking a major card hits its `lobby_tag:{TAG}` button.
        let sov_btn = screen
            .widgets
            .iter()
            .find(|w| w.name == "country" && w.action_key() == "lobby_tag:SOV")
            .unwrap();
        let hit = screen
            .button_at(
                sov_btn.rect.0 + sov_btn.rect.2 * 0.5,
                sov_btn.rect.1 + sov_btn.rect.3 * 0.5,
            )
            .expect("SOV country_entry hit");
        assert_eq!(screen.widgets[hit].action_key(), "lobby_tag:SOV");

        // Toggling `show_countries = false` leaves the entire map center clickable!
        handle_lobby_click("lobby_toggle_countries", &mut lobby);
        assert!(!lobby.show_countries);
        let map_screen = build_lobby_screen(&ui, &lobby, (1280.0, 720.0), &mut sink);
        assert!(
            map_screen.widget_at(640.0, 360.0).is_none(),
            "center map must be unobstructed when interesting_countries window is toggled off"
        );
        let scen_btn = map_screen
            .widgets
            .iter()
            .find(|w| w.name == "scenario_button")
            .unwrap();
        let hit = map_screen
            .button_at(
                scen_btn.rect.0 + scen_btn.rect.2 * 0.5,
                scen_btn.rect.1 + scen_btn.rect.3 * 0.5,
            )
            .expect("scenario_button hit");
        assert_eq!(map_screen.widgets[hit].action_key(), "lobby_cycle_bm");
    }
}





