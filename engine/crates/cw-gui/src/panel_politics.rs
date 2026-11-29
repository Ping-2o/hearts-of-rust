//! Interactive Politics overlay (`countrypoliticsview`) and Decisions panel
//! (`countrydecisionview`) built directly on [`Screen`] with HOI4 sprites,
//! BMFont text, and clickable action widgets.

use crate::screens::{Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui, UiViewState};
use crate::ui_bind::{decode_image_file, normalize_tex_path};
use cw_ui::loc::styled_runs;
use cw_ui::{Rgba, SpriteDef, SpriteKind};
use cw_world::runtime::FOCUS_POINT_DAYS;

const SOLID_TEX_KEY: &str = "__cw_solid_white__";
const LAW_PP_COST: f64 = 150.0;

const ECONOMY_LAWS: &[(&str, &str)] = &[
    ("undisturbed_isolation", "Undisturbed Isolation"),
    ("isolation", "Isolation"),
    ("civilian_economy", "Civilian Economy"),
    ("low_economic_mobilisation", "Early Mobilization"),
    ("partial_economic_mobilisation", "Partial Mobilization"),
    ("war_economy", "War Economy"),
    ("tot_economic_mobilisation", "Total Mobilization"),
];

const TRADE_LAWS: &[(&str, &str)] = &[
    ("free_trade", "Free Trade"),
    ("export_focus", "Export Focus"),
    ("limited_exports", "Limited Exports"),
    ("closed_economy", "Closed Economy"),
];

const MOBILIZATION_LAWS: &[(&str, &str)] = &[
    ("disarmed_nation", "Disarmed Nation"),
    ("volunteer_only", "Volunteer Only"),
    ("limited_conscription", "Limited Conscription"),
    ("extensive_conscription", "Extensive Conscription"),
    ("service_by_requirement", "Service by Requirement"),
    ("all_adults_serve", "All Adults Serve"),
    ("scraping_the_barrel", "Scraping the Barrel"),
];

const FALLBACK_ADVISORS: &[(&str, &str)] = &[
    ("silent_workhorse", "Silent Workhorse"),
    ("captain_of_industry", "Captain of Industry"),
    ("war_industrialist", "War Industrialist"),
    ("popular_figurehead", "Popular Figurehead"),
    ("prince_of_terror", "Prince of Terror"),
    ("backroom_backstabber", "Backroom Backstabber"),
];

const POLITICS_SLOTS: &[(&str, &str)] = &[
    ("economy", "Economy Law"),
    ("trade_laws", "Trade Law"),
    ("mobilization_laws", "Conscription Law"),
    ("political_advisor", "Political Advisor"),
];

// ---------------------------------------------------------------------------
// Politics Panel Additions
// ---------------------------------------------------------------------------

/// Transient UI state for interactive overlays on `countrypoliticsview`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PoliticsPanelState {
    pub picker_slot: Option<String>,
    pub scroll_y: f32,
}

/// Action emitted by clicking an interactive widget in `countrypoliticsview`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PoliticsAction {
    None,
    OpenFocusTree,
    OpenSlotPicker(String),
    CloseSlotPicker,
    PickIdea { slot: String, idea: String },
    Close,
}

/// Route a widget click inside `countrypoliticsview` to a [`PoliticsAction`].
pub fn handle_politics_click(
    widget_name: &str,
    panel: &mut PoliticsPanelState,
) -> PoliticsAction {
    if widget_name == "pol_open_focus" {
        panel.picker_slot = None;
        return PoliticsAction::OpenFocusTree;
    }
    if widget_name == "pol_picker_close" {
        panel.picker_slot = None;
        return PoliticsAction::CloseSlotPicker;
    }
    if let Some(slot) = widget_name.strip_prefix("pol_slot:") {
        if slot.is_empty() {
            return PoliticsAction::None;
        }
        if panel.picker_slot.as_deref() == Some(slot) {
            panel.picker_slot = None;
            return PoliticsAction::CloseSlotPicker;
        }
        panel.picker_slot = Some(slot.to_string());
        return PoliticsAction::OpenSlotPicker(slot.to_string());
    }
    if let Some(rest) = widget_name.strip_prefix("pol_pick:") {
        if let Some((slot, idea)) = rest.split_once(':') {
            if !slot.is_empty() && !idea.is_empty() {
                panel.picker_slot = None;
                return PoliticsAction::PickIdea {
                    slot: slot.to_string(),
                    idea: idea.to_string(),
                };
            }
        }
        return PoliticsAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        panel.picker_slot = None;
        return PoliticsAction::Close;
    }
    PoliticsAction::None
}

/// Append interactive National Focus card, National Spirits row, clickable
/// Law & Advisor slot cards, and optional side Idea Picker onto a rendered
/// `countrypoliticsview` [`Screen`].
pub fn append_politics_interactive(
    screen: &mut Screen,
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    panel: &PoliticsPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let solid = solid_tex(sink);
    let default_w = 548.0_f32.min((vw - 16.0).max(280.0));
    let default_h = (vh - 88.0).clamp(460.0, 740.0);
    let (px, py, pw, ph) = screen
        .widgets
        .first()
        .map(|w| w.rect)
        .filter(|r| r.2 >= 260.0 && r.3 >= 240.0)
        .unwrap_or((0.0, 78.0_f32.min((vh - default_h).max(0.0)), default_w, default_h));

    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let pp = country_state.map(|s| s.political_power).unwrap_or(0.0);

    // 1. Active National Focus card button (`pol_open_focus`).
    let focus_w = (pw - 224.0).clamp(180.0, 320.0);
    let focus_x = px + (pw - focus_w - 14.0).max(14.0);
    let focus_y = py + 52.0;
    let focus_h = 68.0;
    let focus_qi = push_rect(screen, (focus_x, focus_y), (focus_w, focus_h), [0.14, 0.17, 0.21, 0.95], None, solid);
    push_border(screen, (focus_x, focus_y), (focus_w, focus_h), 1.5, [0.56, 0.52, 0.36, 0.95], None, solid);

    let active_focus = country_state.and_then(|s| s.focus.as_deref());
    let focus_def = active_focus.and_then(|fid| world.focus_db.focus(fid));
    let icon_pad = if let Some(icon) = focus_def.and_then(|f| f.icon.as_deref()) {
        push_sprite_or_fill(
            screen,
            ui,
            &[icon],
            (focus_x + 8.0, focus_y + 10.0),
            (48.0, 48.0),
            [0.20, 0.24, 0.30, 0.92],
            None,
            sink,
            solid,
        );
        64.0
    } else {
        12.0
    };

    if let Some(fid) = active_focus {
        let fname = ui.loc.get(fid).map(str::to_string).unwrap_or_else(|| pretty_id(fid));
        let cost_days = focus_def
            .and_then(|f| f.cost)
            .unwrap_or(10)
            .max(1) as f64
            * FOCUS_POINT_DAYS;
        let progress = country_state.map(|s| s.focus_progress).unwrap_or(0.0);
        let ratio = (progress / cost_days).clamp(0.0, 1.0) as f32;

        push_text_bmfont(
            screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            &fname,
            (focus_x + icon_pad, focus_y + 8.0),
            ((focus_w - icon_pad - 10.0).max(40.0), 22.0),
            "left",
            "center",
            false,
            Some([0.96, 0.93, 0.80, 1.0]),
            None,
            sink,
        );
        let prog_str = format!("{progress:.0} / {cost_days:.0} days");
        push_text_bmfont(
            screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &prog_str,
            (focus_x + icon_pad, focus_y + 28.0),
            ((focus_w - icon_pad - 10.0).max(40.0), 16.0),
            "left",
            "center",
            false,
            Some([0.78, 0.84, 0.74, 1.0]),
            None,
            sink,
        );
        let bx = focus_x + icon_pad;
        let bw = (focus_w - icon_pad - 12.0).max(40.0);
        let by = focus_y + 50.0;
        push_rect(screen, (bx, by), (bw, 10.0), [0.06, 0.07, 0.09, 0.95], None, solid);
        if ratio > 0.0 {
            push_rect(screen, (bx + 1.0, by + 1.0), ((bw - 2.0) * ratio, 8.0), [0.34, 0.70, 0.36, 0.96], None, solid);
        }
    } else {
        push_text_bmfont(
            screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "Select a National Focus",
            (focus_x + 10.0, focus_y + 10.0),
            (focus_w - 20.0, focus_h - 20.0),
            "center",
            "center",
            false,
            Some([0.96, 0.88, 0.56, 1.0]),
            None,
            sink,
        );
    }

    screen.widgets.push(ScreenWidget {
        name: "pol_open_focus".into(),
        kind: "buttonType",
        rect: (focus_x, focus_y, focus_w, focus_h),
        quads: vec![focus_qi],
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

    // 2. National Spirits row (resolved `GFX_idea_*` icons + names).
    let inner_x = px + 14.0;
    let inner_w = (pw - 28.0).max(200.0);
    let spirits_y = (py + 224.0).min(py + ph - 210.0);
    let spirits_h = 74.0;
    push_rect(screen, (inner_x, spirits_y), (inner_w, spirits_h), [0.10, 0.12, 0.15, 0.90], None, solid);
    push_border(screen, (inner_x, spirits_y), (inner_w, spirits_h), 1.0, [0.34, 0.36, 0.42, 0.88], None, solid);
    push_text_bmfont(
        screen,
        ui,
        &["hoi_16mbs", "hoi_18mbs"],
        "National Spirits",
        (inner_x + 8.0, spirits_y + 4.0),
        (inner_w - 16.0, 18.0),
        "left",
        "center",
        false,
        Some([0.86, 0.82, 0.68, 1.0]),
        None,
        sink,
    );

    let spirits: Vec<&str> = country_state
        .map(|s| {
            s.ideas
                .iter()
                .map(String::as_str)
                .filter(|id| !is_law_idea(id))
                .take(6)
                .collect()
        })
        .unwrap_or_default();

    if spirits.is_empty() {
        push_text_bmfont(
            screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            "None",
            (inner_x + 10.0, spirits_y + 30.0),
            (inner_w - 20.0, 24.0),
            "left",
            "center",
            false,
            Some([0.65, 0.68, 0.72, 1.0]),
            None,
            sink,
        );
    } else {
        let slot_w = ((inner_w - 16.0) / spirits.len().max(1) as f32).min(124.0);
        for (idx, spirit_id) in spirits.iter().enumerate() {
            let sx = inner_x + 8.0 + idx as f32 * slot_w;
            let sy = spirits_y + 24.0;
            let gfx_key = format!("GFX_idea_{spirit_id}");
            push_sprite_or_fill(
                screen,
                ui,
                &[gfx_key.as_str(), "GFX_idea_unknown"],
                (sx, sy),
                (36.0, 36.0),
                [0.22, 0.25, 0.30, 0.94],
                None,
                sink,
                solid,
            );
            let sname = ui.loc.get(spirit_id).map(str::to_string).unwrap_or_else(|| pretty_id(spirit_id));
            push_text_bmfont(
                screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                &sname,
                (sx + 40.0, sy + 2.0),
                ((slot_w - 44.0).max(24.0), 34.0),
                "left",
                "center",
                true,
                Some([0.88, 0.89, 0.90, 1.0]),
                None,
                sink,
            );
        }
    }

    // 3. Clickable Law & Advisor slot cards (2x2 grid).
    let slots_y = spirits_y + spirits_h + 12.0;
    let gap = 8.0;
    let card_w = ((inner_w - gap) * 0.5).max(110.0);
    let card_h = 58.0;

    for (idx, &(slot_id, slot_title)) in POLITICS_SLOTS.iter().enumerate() {
        let col = idx % 2;
        let row = idx / 2;
        let cx = inner_x + col as f32 * (card_w + gap);
        let cy = slots_y + row as f32 * (card_h + gap);
        let is_open = panel.picker_slot.as_deref() == Some(slot_id);

        let bg = if is_open {
            [0.28, 0.25, 0.14, 0.96]
        } else {
            [0.14, 0.16, 0.20, 0.94]
        };
        let border = if is_open {
            [0.92, 0.78, 0.34, 1.0]
        } else {
            [0.38, 0.41, 0.47, 0.92]
        };
        let qi = push_rect(screen, (cx, cy), (card_w, card_h), bg, None, solid);
        push_border(screen, (cx, cy), (card_w, card_h), if is_open { 2.0 } else { 1.0 }, border, None, solid);

        let current_idea = current_idea_for_slot(world, country_state, slot_id);
        let icon_key = current_idea
            .as_deref()
            .map(|id| format!("GFX_idea_{id}"))
            .unwrap_or_else(|| "GFX_idea_unknown".into());
        push_sprite_or_fill(
            screen,
            ui,
            &[icon_key.as_str(), "GFX_idea_unknown"],
            (cx + 8.0, cy + 10.0),
            (38.0, 38.0),
            [0.20, 0.22, 0.26, 0.94],
            None,
            sink,
            solid,
        );
        push_text_bmfont(
            screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            slot_title,
            (cx + 52.0, cy + 6.0),
            ((card_w - 58.0).max(40.0), 18.0),
            "left",
            "center",
            false,
            Some([0.78, 0.76, 0.64, 1.0]),
            None,
            sink,
        );
        let cur_label = current_idea
            .as_deref()
            .map(|id| idea_display_name(ui, id))
            .unwrap_or_else(|| "Empty".to_string());
        push_text_bmfont(
            screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            &cur_label,
            (cx + 52.0, cy + 26.0),
            ((card_w - 58.0).max(40.0), 24.0),
            "left",
            "center",
            false,
            Some([0.95, 0.94, 0.90, 1.0]),
            None,
            sink,
        );
        screen.widgets.push(ScreenWidget {
            name: format!("pol_slot:{slot_id}"),
            kind: "buttonType",
            rect: (cx, cy, card_w, card_h),
            quads: vec![qi],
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

    // 4. Side Idea/Law Picker when `panel.picker_slot` is `Some(slot)`.
    if let Some(ref slot) = panel.picker_slot {
        append_slot_picker(
            screen,
            ui,
            world,
            country_state,
            slot,
            pp,
            panel.scroll_y,
            (px, py, pw, ph),
            (vw, vh),
            sink,
            solid,
        );
    }

    screen.dirty = true;
}

#[allow(clippy::too_many_arguments)]
fn append_slot_picker(
    screen: &mut Screen,
    ui: &Ui,
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    slot: &str,
    pp: f64,
    scroll_y: f32,
    panel_bounds: (f32, f32, f32, f32),
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
    solid: TexId,
) {
    let (px, py, pw, _) = panel_bounds;
    let (vw, vh) = viewport;
    let picker_w = 310.0_f32.min((vw - 20.0).max(200.0));
    let picker_x = (px + pw + 8.0).min((vw - picker_w - 8.0).max(8.0));
    let picker_y = py + 48.0;
    let options = options_for_slot(world, country_state, slot);
    let current = current_idea_for_slot(world, country_state, slot);

    let row_h = 44.0;
    let row_gap = 6.0;
    let picker_h = (58.0 + options.len() as f32 * (row_h + row_gap) + 12.0)
        .min((vh - picker_y - 12.0).max(180.0));

    let (bg_quads, _, _) = push_sprite_or_fill(
        screen,
        ui,
        &["GFX_tiled_plain_bg"],
        (picker_x, picker_y),
        (picker_w, picker_h),
        [0.12, 0.14, 0.17, 0.97],
        None,
        sink,
        solid,
    );
    push_border(screen, (picker_x, picker_y), (picker_w, picker_h), 1.5, [0.56, 0.54, 0.40, 0.95], None, solid);
    screen.widgets.push(ScreenWidget {
        name: format!("pol_picker:{slot}"),
        kind: "containerWindowType",
        rect: (picker_x, picker_y, picker_w, picker_h),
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

    let title = POLITICS_SLOTS
        .iter()
        .find(|(id, _)| *id == slot)
        .map(|(_, t)| *t)
        .unwrap_or(slot);
    push_text_bmfont(
        screen,
        ui,
        &["hoi_20b", "hoi_18mbs"],
        title,
        (picker_x + 12.0, picker_y + 10.0),
        (picker_w - 52.0, 26.0),
        "left",
        "center",
        false,
        Some([0.96, 0.91, 0.72, 1.0]),
        None,
        sink,
    );
    push_action_button(
        screen,
        ui,
        "pol_picker_close",
        "X",
        (picker_x + picker_w - 34.0, picker_y + 10.0),
        (24.0, 24.0),
        [0.42, 0.18, 0.18, 0.96],
        None,
        sink,
        solid,
    );

    let list_y = picker_y + 44.0;
    let list_h = (picker_h - 54.0).max(40.0);
    let clip = Some(rect_to_scissor((picker_x + 8.0, list_y, picker_w - 16.0, list_h), viewport));
    let scroll = scroll_y.max(0.0);

    for (idx, (idea_id, fallback_name)) in options.iter().enumerate() {
        let ry = list_y + idx as f32 * (row_h + row_gap) - scroll;
        if ry + row_h < list_y || ry > list_y + list_h {
            continue;
        }
        let is_active = current.as_deref() == Some(idea_id.as_str());
        let affordable = pp >= LAW_PP_COST && !is_active;
        let bg = if is_active {
            [0.24, 0.30, 0.20, 0.96]
        } else if affordable {
            [0.18, 0.21, 0.25, 0.96]
        } else {
            [0.14, 0.15, 0.17, 0.92]
        };
        let qi = push_rect(screen, (picker_x + 10.0, ry), (picker_w - 20.0, row_h), bg, clip, solid);
        push_border(
            screen,
            (picker_x + 10.0, ry),
            (picker_w - 20.0, row_h),
            1.0,
            if is_active {
                [0.46, 0.78, 0.44, 0.95]
            } else {
                [0.40, 0.43, 0.48, 0.88]
            },
            clip,
            solid,
        );

        let icon_key = format!("GFX_idea_{idea_id}");
        push_sprite_or_fill(
            screen,
            ui,
            &[icon_key.as_str(), "GFX_idea_unknown"],
            (picker_x + 16.0, ry + 5.0),
            (34.0, 34.0),
            [0.22, 0.24, 0.28, 0.92],
            clip,
            sink,
            solid,
        );
        let label = ui
            .loc
            .get(idea_id)
            .map(str::to_string)
            .unwrap_or_else(|| fallback_name.clone());
        push_text_bmfont(
            screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &label,
            (picker_x + 56.0, ry + 4.0),
            ((picker_w - 134.0).max(50.0), row_h - 8.0),
            "left",
            "center",
            true,
            Some(if affordable || is_active {
                [0.95, 0.94, 0.88, 1.0]
            } else {
                [0.64, 0.65, 0.68, 1.0]
            }),
            clip,
            sink,
        );
        let cost_label = if is_active {
            "Active".to_string()
        } else {
            format!("{:.0} PP", LAW_PP_COST)
        };
        push_text_bmfont(
            screen,
            ui,
            &["hoi_16mbs", "hoi_18mbs"],
            &cost_label,
            (picker_x + picker_w - 74.0, ry + 4.0),
            (58.0, row_h - 8.0),
            "right",
            "center",
            false,
            Some(if is_active {
                [0.54, 0.88, 0.54, 1.0]
            } else if pp >= LAW_PP_COST {
                [0.96, 0.86, 0.44, 1.0]
            } else {
                [0.86, 0.42, 0.40, 1.0]
            }),
            clip,
            sink,
        );

        screen.widgets.push(ScreenWidget {
            name: format!("pol_pick:{slot}:{idea_id}"),
            kind: "buttonType",
            rect: (picker_x + 10.0, ry, picker_w - 20.0, row_h),
            quads: vec![qi],
            frames: 1,
            frame: 0,
            frame_dir_y: false,
            state: if affordable { 0 } else { 4 },
            is_button: true,
            always_transparent: false,
            no_down_effect: false,
            only_disable: false,
            click_id: None,
            tooltip: None,
        });
    }
}

// ---------------------------------------------------------------------------
// Decisions Panel (`countrydecisionview`)
// ---------------------------------------------------------------------------

/// Transient UI state for the interactive Decisions panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecisionsPanelState {
    pub scroll_y: f32,
}

/// Action emitted by clicking a widget inside the Decisions panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecisionsAction {
    None,
    TakeDecision(String),
    Close,
}

/// Display row for one available or active decision.
#[derive(Clone, Debug, PartialEq)]
pub struct DecisionRowData {
    pub id: String,
    pub category: String,
    pub name: String,
    pub pp_cost: f32,
    pub can_take: bool,
    pub days_left: Option<u32>,
}

/// Route a widget click inside the Decisions panel to a [`DecisionsAction`].
pub fn handle_decisions_click(widget_name: &str) -> DecisionsAction {
    if let Some(id) = widget_name.strip_prefix("decision_take:") {
        if !id.is_empty() {
            return DecisionsAction::TakeDecision(id.to_string());
        }
        return DecisionsAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        return DecisionsAction::Close;
    }
    DecisionsAction::None
}

/// Build the interactive Decisions panel [`Screen`] with category-grouped
/// scrollable rows, PP cost badges, and clickable `decision_take:{id}` buttons.
pub fn build_decisions_screen(
    ui: &Ui,
    rows: &[DecisionRowData],
    panel: &DecisionsPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let solid = solid_tex(sink);
    let (mut screen, bounds) = load_or_build_shell(
        ui,
        "countrydecisionview",
        "EVENTS AND DECISIONS",
        (vw, vh),
        sink,
        solid,
    );

    let (px, py, pw, ph) = bounds;
    let pad = 14.0;
    let inner_x = px + pad;
    let inner_w = (pw - 2.0 * pad).max(180.0);
    let list_y = py + 54.0;
    let list_h = (py + ph - pad - list_y).max(80.0);
    let clip = Some(rect_to_scissor((inner_x, list_y, inner_w, list_h), (vw, vh)));

    if rows.is_empty() {
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs"],
            "No decisions currently available.",
            (inner_x + 10.0, list_y + 18.0),
            (inner_w - 20.0, 32.0),
            "center",
            "top",
            false,
            Some([0.72, 0.74, 0.78, 1.0]),
            clip,
            sink,
        );
        screen.dirty = true;
        return screen;
    }

    // Group rows by category while preserving first-seen category order.
    let mut groups: Vec<(&str, Vec<&DecisionRowData>)> = Vec::new();
    for row in rows {
        if let Some((_, bucket)) = groups.iter_mut().find(|(cat, _)| *cat == row.category.as_str()) {
            bucket.push(row);
        } else {
            groups.push((row.category.as_str(), vec![row]));
        }
    }

    let mut cur_y = list_y - panel.scroll_y.max(0.0);
    let cat_h = 28.0;
    let row_h = 46.0;

    for (cat, items) in groups {
        if cur_y + cat_h >= list_y && cur_y <= list_y + list_h {
            push_rect(&mut screen, (inner_x, cur_y), (inner_w, cat_h), [0.18, 0.21, 0.25, 0.95], clip, solid);
            push_border(&mut screen, (inner_x, cur_y), (inner_w, cat_h), 1.0, [0.46, 0.48, 0.52, 0.90], clip, solid);
            let cat_label = ui.loc.get(cat).map(str::to_string).unwrap_or_else(|| pretty_id(cat));
            push_text_bmfont(
                &mut screen,
                ui,
                &["hoi_18mbs", "hoi_16mbs"],
                &cat_label,
                (inner_x + 10.0, cur_y + 2.0),
                (inner_w - 20.0, cat_h - 4.0),
                "left",
                "center",
                false,
                Some([0.96, 0.90, 0.68, 1.0]),
                clip,
                sink,
            );
        }
        cur_y += cat_h + 4.0;

        for row in items {
            if cur_y + row_h >= list_y && cur_y <= list_y + list_h {
                let row_bg = if row.can_take {
                    [0.13, 0.15, 0.19, 0.94]
                } else {
                    [0.11, 0.12, 0.14, 0.88]
                };
                push_rect(&mut screen, (inner_x, cur_y), (inner_w, row_h), row_bg, clip, solid);
                push_border(&mut screen, (inner_x, cur_y), (inner_w, row_h), 1.0, [0.30, 0.33, 0.38, 0.88], clip, solid);

                let dname = ui.loc.get(&row.name).unwrap_or(&row.name);
                let title_w = (inner_w - 178.0).max(60.0);
                push_text_bmfont(
                    &mut screen,
                    ui,
                    &["hoi_16mbs", "hoi_18mbs"],
                    dname,
                    (inner_x + 10.0, cur_y + 4.0),
                    (title_w, row_h - 8.0),
                    "left",
                    "center",
                    true,
                    Some(if row.can_take {
                        [0.94, 0.93, 0.88, 1.0]
                    } else {
                        [0.62, 0.64, 0.68, 1.0]
                    }),
                    clip,
                    sink,
                );

                // Optional countdown or PP cost badge.
                let badge_x = inner_x + inner_w - 162.0;
                let badge_text = if let Some(days) = row.days_left {
                    format!("{days}d | {:.0} PP", row.pp_cost)
                } else {
                    format!("{:.0} PP", row.pp_cost)
                };
                push_rect(&mut screen, (badge_x, cur_y + 10.0), (80.0, 26.0), [0.08, 0.09, 0.12, 0.92], clip, solid);
                push_text_bmfont(
                    &mut screen,
                    ui,
                    &["hoi_16mbs", "hoi_18mbs"],
                    &badge_text,
                    (badge_x + 2.0, cur_y + 10.0),
                    (76.0, 26.0),
                    "center",
                    "center",
                    false,
                    Some(if row.can_take {
                        [0.96, 0.86, 0.44, 1.0]
                    } else {
                        [0.64, 0.56, 0.44, 1.0]
                    }),
                    clip,
                    sink,
                );

                // Clickable "Take" button (`decision_take:{id}`), dimmed when `!can_take`.
                let btn_x = inner_x + inner_w - 76.0;
                let btn_y = cur_y + 8.0;
                let btn_w = 68.0;
                let btn_h = 30.0;
                let btn_col = if row.can_take {
                    [0.22, 0.36, 0.24, 0.96]
                } else {
                    [0.20, 0.21, 0.22, 0.80]
                };
                let qi = push_rect(&mut screen, (btn_x, btn_y), (btn_w, btn_h), btn_col, clip, solid);
                if !row.can_take {
                    if let Some(q) = screen.quads.get_mut(qi) {
                        q.desat = 1.0;
                    }
                }
                push_border(
                    &mut screen,
                    (btn_x, btn_y),
                    (btn_w, btn_h),
                    1.0,
                    if row.can_take {
                        [0.52, 0.72, 0.52, 0.95]
                    } else {
                        [0.34, 0.35, 0.36, 0.80]
                    },
                    clip,
                    solid,
                );
                push_text_bmfont(
                    &mut screen,
                    ui,
                    &["hoi_16mbs", "hoi_18mbs"],
                    "Take",
                    (btn_x + 2.0, btn_y + 2.0),
                    (btn_w - 4.0, btn_h - 4.0),
                    "center",
                    "center",
                    false,
                    Some(if row.can_take {
                        [0.96, 0.96, 0.92, 1.0]
                    } else {
                        [0.58, 0.60, 0.62, 0.85]
                    }),
                    clip,
                    sink,
                );
                screen.widgets.push(ScreenWidget {
                    name: format!("decision_take:{}", row.id),
                    kind: "buttonType",
                    rect: (btn_x, btn_y, btn_w, btn_h),
                    quads: vec![qi],
                    frames: 1,
                    frame: 0,
                    frame_dir_y: false,
                    state: if row.can_take { 0 } else { 4 },
                    is_button: true,
                    always_transparent: false,
                    no_down_effect: false,
                    only_disable: false,
                    click_id: None,
                    tooltip: None,
                });
            }
            cur_y += row_h + 4.0;
        }
        cur_y += 6.0;
    }

    screen.dirty = true;
    screen
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn is_law_idea(id: &str) -> bool {
    ECONOMY_LAWS.iter().any(|(k, _)| *k == id)
        || TRADE_LAWS.iter().any(|(k, _)| *k == id)
        || MOBILIZATION_LAWS.iter().any(|(k, _)| *k == id)
}

fn options_for_slot(
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    slot: &str,
) -> Vec<(String, String)> {
    match slot {
        "economy" => ECONOMY_LAWS
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        "trade_laws" => TRADE_LAWS
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        "mobilization_laws" => MOBILIZATION_LAWS
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        "political_advisor" => {
            let mut advisors = Vec::new();
            if let Some(st) = country_state {
                for cid in &st.roster {
                    if let Some(ch) = world.characters.get(cid) {
                        for role in &ch.roles {
                            if role.kind == "advisor"
                                && role.slot.as_deref() == Some("political_advisor")
                            {
                                let token = role
                                    .idea_token
                                    .clone()
                                    .unwrap_or_else(|| ch.id.clone());
                                let label = if ch.name.is_empty() {
                                    pretty_id(&token)
                                } else {
                                    ch.name.clone()
                                };
                                if !advisors.iter().any(|(id, _)| id == &token) {
                                    advisors.push((token, label));
                                }
                            }
                        }
                    }
                }
            }
            if advisors.is_empty() {
                advisors = FALLBACK_ADVISORS
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect();
            }
            advisors
        }
        _ => Vec::new(),
    }
}

fn current_idea_for_slot(
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    slot: &str,
) -> Option<String> {
    let st = country_state?;
    let candidates = options_for_slot(world, Some(st), slot);
    for idea in &st.ideas {
        if candidates.iter().any(|(id, _)| id == idea) {
            return Some(idea.clone());
        }
    }
    None
}

fn idea_display_name(ui: &Ui, idea_id: &str) -> String {
    if let Some(loc) = ui.loc.get(idea_id) {
        return loc.to_string();
    }
    for list in [ECONOMY_LAWS, TRADE_LAWS, MOBILIZATION_LAWS, FALLBACK_ADVISORS] {
        if let Some((_, label)) = list.iter().find(|(k, _)| *k == idea_id) {
            return (*label).to_string();
        }
    }
    pretty_id(idea_id)
}

fn pretty_id(raw: &str) -> String {
    raw.split('_')
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut ch = w.chars();
            match ch.next() {
                Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    let h = haystack.as_bytes();
    if needle.is_empty() || h.len() < needle.len() {
        return false;
    }
    h.windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn load_or_build_shell(
    ui: &Ui,
    window_name: &str,
    title: &str,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
    solid: TexId,
) -> (Screen, (f32, f32, f32, f32)) {
    let (vw, vh) = viewport;
    let default_w = 548.0_f32.min((vw - 16.0).max(280.0));
    let default_h = (vh - 88.0).clamp(320.0, 720.0);
    let default_bounds = (0.0, 78.0_f32.min((vh - default_h).max(0.0)), default_w, default_h);

    if ui.gui.windows.contains_key(window_name) {
        let view_state = UiViewState::default();
        if let Ok(screen) = Screen::load(ui, window_name, (0.0, 0.0, vw, vh), &view_state, sink) {
            let bounds = screen
                .widgets
                .first()
                .map(|w| w.rect)
                .filter(|r| r.2 >= 240.0 && r.3 >= 200.0)
                .unwrap_or(default_bounds);
            return (screen, bounds);
        }
    }

    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    let (px, py, pw, ph) = default_bounds;
    let (bg_quads, _, _) = push_sprite_or_fill(
        &mut screen,
        ui,
        &["GFX_tiled_plain_bg"],
        (px, py),
        (pw, ph),
        [0.11, 0.13, 0.16, 0.96],
        None,
        sink,
        solid,
    );
    push_border(&mut screen, (px, py), (pw, ph), 2.0, [0.42, 0.44, 0.48, 0.95], None, solid);
    screen.widgets.push(ScreenWidget {
        name: window_name.to_string(),
        kind: "containerWindowType",
        rect: default_bounds,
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
    push_rect(&mut screen, (px + 2.0, py + 2.0), (pw - 4.0, 42.0), [0.07, 0.09, 0.11, 0.95], None, solid);
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20b", "hoi_18mbs"],
        title,
        (px + 14.0, py + 6.0),
        (pw - 64.0, 34.0),
        "left",
        "center",
        false,
        Some([0.95, 0.91, 0.78, 1.0]),
        None,
        sink,
    );
    push_action_button(
        &mut screen,
        ui,
        "close_button",
        "X",
        (px + pw - 38.0, py + 9.0),
        (28.0, 28.0),
        [0.44, 0.18, 0.18, 0.96],
        None,
        sink,
        solid,
    );

    (screen, default_bounds)
}

#[allow(clippy::too_many_arguments)]
fn push_action_button(
    screen: &mut Screen,
    ui: &Ui,
    name: &str,
    label: &str,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    solid: TexId,
) {
    let qi = push_rect(screen, pos, size, color, scissor, solid);
    push_border(screen, pos, size, 1.0, [0.54, 0.56, 0.60, 0.90], scissor, solid);
    push_text_bmfont(
        screen,
        ui,
        &["hoi_16mbs", "hoi_18mbs"],
        label,
        (pos.0 + 2.0, pos.1 + 1.0),
        ((size.0 - 4.0).max(4.0), (size.1 - 2.0).max(4.0)),
        "center",
        "center",
        false,
        Some([0.96, 0.95, 0.92, 1.0]),
        scissor,
        sink,
    );
    screen.widgets.push(ScreenWidget {
        name: name.to_string(),
        kind: "buttonType",
        rect: (pos.0, pos.1, size.0, size.1),
        quads: vec![qi],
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

fn solid_tex(sink: &mut impl TextureSink) -> TexId {
    let key = TexKey::Sprite(SOLID_TEX_KEY.to_string());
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
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    tex: TexId,
) -> usize {
    let idx = screen.quads.len();
    screen.quads.push(ScreenQuad {
        pos,
        size,
        texture: tex,
        uv: (0.0, 0.0, 1.0, 1.0),
        color,
        desat: 0.0,
        scissor,
    });
    idx
}

fn push_border(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    t: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    tex: TexId,
) {
    let (x, y) = pos;
    let (w, h) = size;
    push_rect(screen, (x, y), (w, t), color, scissor, tex);
    push_rect(screen, (x, y + h - t), (w, t), color, scissor, tex);
    push_rect(screen, (x, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, tex);
    push_rect(screen, (x + w - t, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, tex);
}

fn rect_to_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32)) -> [u32; 4] {
    let x0 = rect.0.max(0.0).min(viewport.0);
    let y0 = rect.1.max(0.0).min(viewport.1);
    let x1 = (rect.0 + rect.2).max(x0).min(viewport.0);
    let y1 = (rect.1 + rect.3).max(y0).min(viewport.1);
    [
        x0.floor() as u32,
        y0.floor() as u32,
        (x1 - x0).ceil().max(1.0) as u32,
        (y1 - y0).ceil().max(1.0) as u32,
    ]
}

fn resolve_sprite<'a>(
    ui: &'a Ui,
    sprite_name: &str,
    sink: &mut impl TextureSink,
) -> Option<((TexId, u32, u32), &'a SpriteDef)> {
    let def = ui.gfx.sprites.get(sprite_name)?;
    let rel = def.texture().or_else(|| def.texture_file1())?;
    let path = normalize_tex_path(&ui.game_dir, rel)?;
    let key = TexKey::Sprite(path.to_string_lossy().into_owned());
    let tex = if let Some(hit) = sink.get(&key) {
        hit
    } else {
        let rgba = decode_image_file(&path)?;
        sink.upload(key, &rgba)
    };
    Some((tex, def))
}

#[allow(clippy::too_many_arguments)]
fn push_sprite_or_fill(
    screen: &mut Screen,
    ui: &Ui,
    candidates: &[&str],
    pos: (f32, f32),
    size: (f32, f32),
    fallback_color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    solid: TexId,
) -> (Vec<usize>, u32, bool) {
    for &name in candidates {
        if let Some(((tex_id, tw, th), def)) = resolve_sprite(ui, name, sink) {
            let frames = def.no_of_frames().max(1);
            let dir_y = def.frame_dir_y();
            let mut quads = Vec::new();
            if def.kind == SpriteKind::CorneredTileSprite {
                push_nine_slice(screen, pos, size, (tex_id, tw, th), def, scissor, &mut quads);
            } else {
                let uv = if frames > 1 {
                    let step = 1.0 / frames as f32;
                    if dir_y { (0.0, 0.0, 1.0, step) } else { (0.0, 0.0, step, 1.0) }
                } else {
                    (0.0, 0.0, 1.0, 1.0)
                };
                quads.push(screen.quads.len());
                screen.quads.push(ScreenQuad {
                    pos,
                    size,
                    texture: tex_id,
                    uv,
                    color: [1.0; 4],
                    desat: 0.0,
                    scissor,
                });
            }
            return (quads, frames, dir_y);
        }
    }
    let qi = push_rect(screen, pos, size, fallback_color, scissor, solid);
    (vec![qi], 1, false)
}

fn push_nine_slice(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    tex: (TexId, u32, u32),
    def: &SpriteDef,
    scissor: Option<[u32; 4]>,
    out: &mut Vec<usize>,
) {
    let (tex_id, tw_u, th_u) = tex;
    let (tw, th) = (tw_u as f32, th_u as f32);
    let (x, y) = pos;
    let (w, h) = size;
    if tw <= 0.0 || th <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let (rbw, rbh) = def.border_size().unwrap_or((tw * 0.25, th * 0.25));
    let bw = rbw.max(0.0).min(tw * 0.5).min(w * 0.5);
    let bh = rbh.max(0.0).min(th * 0.5).min(h * 0.5);
    let (ub, vb) = (bw / tw, bh / th);
    let (ur, vb_bot) = ((tw - bw) / tw, (th - bh) / th);
    let mut emit = |qx: f32, qy: f32, qw: f32, qh: f32, uv: (f32, f32, f32, f32)| {
        if qw > 0.0 && qh > 0.0 {
            out.push(screen.quads.len());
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
    let iw = (w - 2.0 * bw).max(0.0);
    let ih = (h - 2.0 * bh).max(0.0);
    emit(x, y, bw, bh, (0.0, 0.0, ub, vb));
    emit(x + w - bw, y, bw, bh, (ur, 0.0, 1.0, vb));
    emit(x, y + h - bh, bw, bh, (0.0, vb_bot, ub, 1.0));
    emit(x + w - bw, y + h - bh, bw, bh, (ur, vb_bot, 1.0, 1.0));
    emit(x + bw, y, iw, bh, (ub, 0.0, ur, vb));
    emit(x + bw, y + h - bh, iw, bh, (ub, vb_bot, ur, 1.0));
    emit(x, y + bh, bw, ih, (0.0, vb, ub, vb_bot));
    emit(x + w - bw, y + bh, bw, ih, (ur, vb, 1.0, vb_bot));
    emit(x + bw, y + bh, iw, ih, (ub, vb, ur, vb_bot));
}

#[allow(clippy::too_many_arguments)]
fn push_text_bmfont(
    screen: &mut Screen,
    ui: &Ui,
    font_candidates: &[&str],
    text: &str,
    pos: (f32, f32),
    size: (f32, f32),
    halign: &str,
    valign: &str,
    word_wrap: bool,
    color_override: Option<[f32; 4]>,
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
) {
    if text.is_empty() || size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    let Some((font_name, loaded)) = font_candidates
        .iter()
        .find_map(|&n| ui.load_font_uploaded(n, sink).map(|f| (n, f)))
    else {
        return;
    };
    let font = &loaded.font;
    let palette = ui.fonts.palette_for(font_name);
    let base = color_override.unwrap_or([
        font.color[0] as f32 / 255.0,
        font.color[1] as f32 / 255.0,
        font.color[2] as f32 / 255.0,
        font.color[3] as f32 / 255.0,
    ]);
    let lh = font.line_height().max(1) as f32;
    let lookup = |ch: char| -> Option<(usize, &cw_ui::fnt::Glyph)> {
        let code = ch as u32;
        font.sources
            .iter()
            .enumerate()
            .find_map(|(si, src)| src.glyph(code).map(|g| (si, g)))
    };
    let space_adv = lookup(' ')
        .map(|(_, g)| g.xadvance as f32)
        .unwrap_or((lh / 3.0).max(1.0));

    let mut lines: Vec<Vec<(char, [f32; 4], usize, f32)>> = Vec::new();
    let mut cur: Vec<(char, [f32; 4], usize, f32)> = Vec::new();
    let mut cur_w = 0.0f32;
    let mut word: Vec<(char, [f32; 4], usize, f32)> = Vec::new();
    let mut word_w = 0.0f32;

    let flush = |lines: &mut Vec<Vec<(char, [f32; 4], usize, f32)>>,
                 cur: &mut Vec<(char, [f32; 4], usize, f32)>,
                 cur_w: &mut f32,
                 word: &mut Vec<(char, [f32; 4], usize, f32)>,
                 word_w: &mut f32| {
        if word.is_empty() {
            return;
        }
        if word_wrap && !cur.is_empty() && (*cur_w + *word_w) > size.0 {
            lines.push(std::mem::take(cur));
            *cur_w = 0.0;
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
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
                lines.push(std::mem::take(&mut cur));
                cur_w = 0.0;
            } else if ch == ' ' {
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
                let (si, adv) = lookup(' ').map(|(s, g)| (s, g.xadvance as f32)).unwrap_or((usize::MAX, space_adv));
                cur.push((' ', col, si, adv));
                cur_w += adv;
            } else {
                let (si, adv) = lookup(ch).map(|(s, g)| (s, g.xadvance as f32)).unwrap_or((usize::MAX, space_adv));
                word.push((ch, col, si, adv));
                word_w += adv;
            }
        }
    }
    flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
    if !cur.is_empty() {
        lines.push(cur);
    }

    let max_lines = ((size.1 / lh).floor() as usize).max(1);
    lines.truncate(max_lines);
    let total_h = lines.len() as f32 * lh;
    let y_off = match valign {
        "center" => ((size.1 - total_h) * 0.5).max(0.0),
        "bottom" => (size.1 - total_h).max(0.0),
        _ => 0.0,
    };

    for (li, line) in lines.iter().enumerate() {
        let trimmed = line.iter().rposition(|(c, _, _, _)| *c != ' ').map(|i| i + 1).unwrap_or(0);
        let lw: f32 = line[..trimmed].iter().map(|(_, _, _, a)| *a).sum();
        let mut pen = match halign {
            "center" => pos.0 + (size.0 - lw).max(0.0) * 0.5,
            "right" => pos.0 + (size.0 - lw).max(0.0),
            _ => pos.0,
        };
        let ly = pos.1 + y_off + li as f32 * lh;
        for &(ch, col, si, adv) in &line[..trimmed] {
            if si != usize::MAX {
                if let Some(g) = font.sources[si].glyph(ch as u32) {
                    if g.w > 0 && g.h > 0 {
                        if let Some(&(tex_id, pw_u, ph_u)) =
                            loaded.page_tex.get(si).and_then(|sp| sp.get(g.page as usize))
                        {
                            let (pw, ph) = (pw_u as f32, ph_u as f32);
                            screen.quads.push(ScreenQuad {
                                pos: (pen + g.xoffset as f32, ly + g.yoffset as f32),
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
                            screen.text_quads += 1;
                        }
                    }
                }
            }
            pen += adv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cw_world::{Country, CountryState, World};
    use std::collections::HashMap;
    use std::path::Path;

    #[derive(Default)]
    struct MockSink {
        map: HashMap<TexKey, (TexId, u32, u32)>,
        next_id: usize,
    }

    impl TextureSink for MockSink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.map.get(key).copied()
        }
        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            if let Some(&hit) = self.map.get(&key) {
                return hit;
            }
            let entry = (TexId(self.next_id), rgba.width, rgba.height);
            self.next_id += 1;
            self.map.insert(key, entry);
            entry
        }
    }

    fn empty_ui() -> Ui {
        Ui::load(Path::new("/nonexistent_cw_gui_test_dir")).expect("empty Ui::load")
    }

    fn sample_world() -> World {
        let mut world = World::default();
        let mut cs = CountryState::default();
        cs.political_power = 200.0;
        cs.focus = Some("GER_rhineland".into());
        cs.focus_progress = 21.0;
        cs.ideas = vec![
            "general_staff".into(),
            "partial_economic_mobilisation".into(),
            "limited_exports".into(),
            "limited_conscription".into(),
        ];
        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                state: Some(cs),
                ..Default::default()
            },
        );
        world
    }

    #[test]
    fn politics_click_routing_and_picker_toggle() {
        let mut st = PoliticsPanelState::default();
        assert_eq!(handle_politics_click("pol_open_focus", &mut st), PoliticsAction::OpenFocusTree);
        assert_eq!(
            handle_politics_click("pol_slot:economy", &mut st),
            PoliticsAction::OpenSlotPicker("economy".into())
        );
        assert_eq!(st.picker_slot.as_deref(), Some("economy"));
        // Clicking the same slot closes the picker.
        assert_eq!(handle_politics_click("pol_slot:economy", &mut st), PoliticsAction::CloseSlotPicker);
        assert_eq!(st.picker_slot, None);

        assert_eq!(
            handle_politics_click("pol_slot:trade_laws", &mut st),
            PoliticsAction::OpenSlotPicker("trade_laws".into())
        );
        assert_eq!(
            handle_politics_click("pol_pick:trade_laws:free_trade", &mut st),
            PoliticsAction::PickIdea {
                slot: "trade_laws".into(),
                idea: "free_trade".into(),
            }
        );
        assert_eq!(st.picker_slot, None);
        assert_eq!(handle_politics_click("close_button", &mut st), PoliticsAction::Close);
    }

    #[test]
    fn politics_overlay_appends_slots_and_side_picker() {
        let ui = empty_ui();
        let world = sample_world();
        let mut sink = MockSink::default();
        let mut screen = Screen {
            quads: Vec::new(),
            widgets: Vec::new(),
            text_quads: 0,
            dirty: false,
        };
        let panel = PoliticsPanelState {
            picker_slot: Some("economy".into()),
            scroll_y: 0.0,
        };
        append_politics_interactive(&mut screen, &ui, &world, "GER", &panel, (1280.0, 720.0), &mut sink);
        assert!(screen.dirty);

        for name in [
            "pol_open_focus",
            "pol_slot:economy",
            "pol_slot:trade_laws",
            "pol_slot:mobilization_laws",
            "pol_slot:political_advisor",
            "pol_pick:economy:war_economy",
        ] {
            let w = screen.widgets.iter().find(|w| w.name == name).unwrap_or_else(|| panic!("missing {name}"));
            assert!(w.is_button);
            assert!(w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 1280.0);
            assert!(w.rect.1 >= 0.0 && w.rect.1 + w.rect.3 <= 720.0);
        }
    }

    #[test]
    fn decisions_click_routing_and_dimmed_rows() {
        assert_eq!(
            handle_decisions_click("decision_take:war_bonds"),
            DecisionsAction::TakeDecision("war_bonds".into())
        );
        assert_eq!(handle_decisions_click("decision_take:"), DecisionsAction::None);
        assert_eq!(handle_decisions_click("close_button"), DecisionsAction::Close);

        let ui = empty_ui();
        let mut sink = MockSink::default();
        let rows = vec![
            DecisionRowData {
                id: "war_bonds".into(),
                category: "economy_decisions".into(),
                name: "War Bonds".into(),
                pp_cost: 50.0,
                can_take: true,
                days_left: None,
            },
            DecisionRowData {
                id: "mefo_bills".into(),
                category: "economy_decisions".into(),
                name: "MEFO Bills".into(),
                pp_cost: 100.0,
                can_take: false,
                days_left: Some(45),
            },
        ];
        let screen = build_decisions_screen(&ui, &rows, &DecisionsPanelState::default(), (1280.0, 720.0), &mut sink);
        let b1 = screen.widgets.iter().find(|w| w.name == "decision_take:war_bonds").expect("war_bonds");
        let b2 = screen.widgets.iter().find(|w| w.name == "decision_take:mefo_bills").expect("mefo_bills");
        assert_eq!(b1.state, 0);
        assert_eq!(b2.state, 4);
        assert_eq!(screen.quads[b2.quads[0]].desat, 1.0);
        assert!(b2.rect.1 > b1.rect.1);
        let hit = screen.button_at(b1.rect.0 + 4.0, b1.rect.1 + 4.0).expect("hit war_bonds");
        assert_eq!(
            handle_decisions_click(&screen.widgets[hit].name),
            DecisionsAction::TakeDecision("war_bonds".into())
        );
    }

    #[test]
    fn politics_advisor_picker_reads_country_roster() {
        let ui = empty_ui();
        let mut world = sample_world();
        world.characters.insert(
            "GER_hjalmar_schacht".into(),
            cw_world::Character {
                id: "GER_hjalmar_schacht".into(),
                name: "Hjalmar Schacht".into(),
                tag: "GER".into(),
                roles: vec![cw_world::CharRole {
                    kind: "advisor".into(),
                    slot: Some("political_advisor".into()),
                    idea_token: Some("GER_hjalmar_schacht".into()),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        world.countries.get_mut("GER").unwrap().state.as_mut().unwrap().roster.push("GER_hjalmar_schacht".into());

        let mut sink = MockSink::default();
        let mut screen = Screen {
            quads: Vec::new(),
            widgets: Vec::new(),
            text_quads: 0,
            dirty: false,
        };
        let panel = PoliticsPanelState {
            picker_slot: Some("political_advisor".into()),
            scroll_y: 0.0,
        };
        append_politics_interactive(&mut screen, &ui, &world, "GER", &panel, (1280.0, 720.0), &mut sink);
        let w = screen
            .widgets
            .iter()
            .find(|w| w.name == "pol_pick:political_advisor:GER_hjalmar_schacht")
            .expect("roster advisor pick row");
        assert!(w.is_button);
    }
}




