//! Interactive Politics (`countrypoliticsview` + `political_ideas_window`) and
//! Decisions (`countrydecisionview`) panels rendered exclusively from shipped
//! Clausewitz `.gui` windows and entry templates via [`Screen::load_with_bindings`],
//! [`GuiBindings`], [`GridEntrySpec`], and [`Screen::stamp_template`].

use crate::screens::{GridEntrySpec, GuiBindings, Screen, TextureSink, Ui, UiViewState};
use cw_world::runtime::FOCUS_POINT_DAYS;
use cw_world::typed::{load_ideas, IdeaDb};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

const LAW_PP_COST: f64 = 150.0;

/// Lazily load and cache `common/ideas` per `game_dir` (World does not carry
/// the idea catalog, but the GUI has the game root).
fn cached_idea_db(game_dir: &Path) -> Arc<IdeaDb> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<IdeaDb>>>> = OnceLock::new();
    if game_dir.as_os_str().is_empty() {
        return Arc::new(IdeaDb::new());
    }
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = map.lock() {
        if let Some(hit) = guard.get(game_dir) {
            return hit.clone();
        }
    }
    let loaded = load_ideas(&game_dir.join("common/ideas")).unwrap_or_default();
    let arc = Arc::new(loaded);
    if let Ok(mut guard) = map.lock() {
        guard.insert(game_dir.to_path_buf(), arc.clone());
    }
    arc
}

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
    ("mobilization_laws", "Conscription Law"),
    ("trade_laws", "Trade Law"),
    ("economy", "Economy Law"),
    ("political_advisor", "Political Advisor"),
];

const IDEOLOGIES: &[(&str, [f32; 4])] = &[
    ("democratic", [0.15, 0.42, 0.85, 1.0]),
    ("communism", [0.78, 0.16, 0.16, 1.0]),
    ("fascism", [0.80, 0.46, 0.14, 1.0]),
    ("neutrality", [0.58, 0.58, 0.58, 1.0]),
];

// ---------------------------------------------------------------------------
// Politics Panel (`countrypoliticsview` + `political_ideas_window`)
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
        panel.scroll_y = 0.0;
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

/// Build the full interactive `countrypoliticsview` [`Screen`] in one
/// [`Screen::load_with_bindings`] pass (plus stamped `political_ideas_window`
/// when `panel.picker_slot` is `Some`).
pub fn build_politics_screen(
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    state: &UiViewState,
    panel: &PoliticsPanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Result<Screen, String> {
    let bindings = build_politics_bindings(ui, world, tag, state, panel);
    let mut screen =
        Screen::load_with_bindings(ui, "countrypoliticsview", viewport, state, &bindings, sink)?;
    tint_party_color_blocks(&mut screen);
    if let Some(ref slot) = panel.picker_slot {
        stamp_political_ideas_window(
            &mut screen,
            ui,
            world,
            tag,
            state,
            slot,
            panel.scroll_y,
            (viewport.2, viewport.3),
            sink,
        );
    }
    screen.dirty = true;
    Ok(screen)
}

/// Attach interactive focus click IDs and stamp shipped `.gui` templates for
/// national spirits (`spirit_idea_entry`), party legend (`political_party_info_entry`),
/// laws & advisors (`country_politics_idea_category_entry` / `political_idea_entry`),
/// and optional idea picker (`political_ideas_window`) onto an existing
/// `countrypoliticsview` [`Screen`].
#[allow(dead_code)]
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
    let synth_state = synthesize_view_state(ui, world, tag);

    // If the caller supplied an empty Screen and `countrypoliticsview` is loaded,
    // construct the full window in one clean `Screen::load_with_bindings` pass.
    if screen.widgets.is_empty() {
        if let Ok(built) = build_politics_screen(
            ui,
            world,
            tag,
            &synth_state,
            panel,
            (0.0, 0.0, vw, vh),
            sink,
        ) {
            *screen = built;
        }
        screen.dirty = true;
        return;
    }

    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let focus_tip = focus_tooltip(ui, world, country_state);
    for w in &mut screen.widgets {
        if w.name == "add_national_goal_button" || w.name == "goal_icon" {
            w.click_id = Some("pol_open_focus".into());
            w.is_button = true;
            w.always_transparent = false;
            w.tooltip = Some(focus_tip.clone());
        }
    }

    // Stamp National Spirits into `spirit_grid` if not already populated.
    if !screen
        .widgets
        .iter()
        .any(|w| w.name == "spirit_idea_entry" || w.name == "idea_entry")
    {
        if let Some(grid_rect) = find_widget_rect(screen, "spirit_grid") {
            let scissor = clamp_scissor(grid_rect, (vw, vh));
            let entries = build_spirit_entries(ui, world, country_state);
            for (i, entry) in entries.iter().enumerate() {
                let slot_rect = (grid_rect.0 + i as f32 * 59.0, grid_rect.1, 59.0, 68.0);
                screen.stamp_template(
                    ui,
                    &entry.template,
                    slot_rect,
                    Some(scissor),
                    &synth_state,
                    &entry.bindings,
                    sink,
                );
            }
        }
    }

    // Stamp Party Popularity Legend into `parties_grid` if not already populated.
    if !screen
        .widgets
        .iter()
        .any(|w| w.name == "political_party_info_entry")
    {
        if let Some(grid_rect) = find_widget_rect(screen, "parties_grid") {
            let scissor = clamp_scissor(grid_rect, (vw, vh));
            let entries = build_party_entries(ui, world, tag, country_state, &synth_state);
            for (i, entry) in entries.iter().enumerate() {
                let slot_rect = (grid_rect.0, grid_rect.1 + i as f32 * 16.0, 230.0, 16.0);
                screen.stamp_template(
                    ui,
                    &entry.template,
                    slot_rect,
                    Some(scissor),
                    &synth_state,
                    &entry.bindings,
                    sink,
                );
            }
            tint_party_color_blocks(screen);
        }
    }

    // Stamp Laws & Advisors into `idea_categories_grid` if not already populated.
    if !screen
        .widgets
        .iter()
        .any(|w| w.name == "country_politics_idea_category_entry")
    {
        if let Some(grid_rect) = find_widget_rect(screen, "idea_categories_grid") {
            let scissor = clamp_scissor(grid_rect, (vw, vh));
            let scroll = if panel.picker_slot.is_none() {
                panel.scroll_y.max(0.0)
            } else {
                0.0
            };
            let entries = build_idea_category_entries(ui, world, country_state, panel);
            for (i, entry) in entries.iter().enumerate() {
                let slot_rect = (
                    grid_rect.0,
                    grid_rect.1 + i as f32 * 106.0 - scroll,
                    64.0,
                    106.0,
                );
                screen.stamp_template(
                    ui,
                    &entry.template,
                    slot_rect,
                    Some(scissor),
                    &synth_state,
                    &entry.bindings,
                    sink,
                );
            }
        }
    }

    // Stamp side Law/Advisor Picker (`political_ideas_window`) when open.
    if let Some(ref slot) = panel.picker_slot {
        stamp_political_ideas_window(
            screen,
            ui,
            world,
            tag,
            &synth_state,
            slot,
            panel.scroll_y,
            (vw, vh),
            sink,
        );
    }

    screen.dirty = true;
}

fn build_politics_bindings(
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    state: &UiViewState,
    panel: &PoliticsPanelState,
) -> GuiBindings {
    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let mut b = GuiBindings::default();

    // 1. Active National Focus (`active_goal`).
    let tip = focus_tooltip(ui, world, country_state);
    b.click_ids
        .insert("add_national_goal_button".into(), "pol_open_focus".into());
    b.click_ids
        .insert("goal_icon".into(), "pol_open_focus".into());
    b.tooltips
        .insert("add_national_goal_button".into(), tip.clone());
    b.tooltips.insert("goal_icon".into(), tip);

    let active_focus = country_state.and_then(|s| s.focus.as_deref());
    if let Some(fid) = active_focus {
        let focus_def = world.focus_db.focus(fid);
        let fname = ui
            .loc
            .get(fid)
            .map(str::to_string)
            .unwrap_or_else(|| pretty_id(fid));
        let cost_days = focus_def
            .and_then(|f| f.cost)
            .unwrap_or(10)
            .max(1) as f64
            * FOCUS_POINT_DAYS;
        let progress = country_state.map(|s| s.focus_progress).unwrap_or(0.0);
        let ratio = (progress / cost_days).clamp(0.0, 1.0) as f32;
        let icon = focus_def
            .and_then(|f| f.icon.as_deref())
            .filter(|s| ui.gfx.sprites.contains_key(*s))
            .unwrap_or("GFX_goal_unknown");

        b.texts.insert("title".into(), fname);
        b.sprites.insert("goal_icon".into(), icon.to_string());
        b.fills.insert("progress".into(), ratio);
        b.texts
            .insert("focus_cost".into(), format!("{progress:.0}/{cost_days:.0}"));
        b.shown.insert("progress".into());
        b.shown.insert("progress_frame".into());
        b.shown.insert("focus_cost".into());
        b.shown.insert("pol_power_icon".into());
    } else {
        // Leave `active_goal/title` on its `.gui` loc key (`POLITICS_ACTIVE_GOAL`) so we
        // don't clobber sibling `national_spirit/title` (`POLITICS_NATIONAL_SPIRIT`).
        b.sprites
            .insert("goal_icon".into(), "GFX_goal_unknown".into());
        b.hidden.insert("progress".into());
        b.hidden.insert("progress_frame".into());
        b.hidden.insert("focus_cost".into());
        b.hidden.insert("pol_power_icon".into());
    }
    b.hidden.insert("faction_icon".into());

    // Leader portrait override when available in character roster + GFX DB.
    if let Some(portrait) = resolve_leader_portrait(ui, world, country_state, &state.ruling_ideology)
    {
        b.sprites.insert("leader".into(), portrait);
    }

    // 2. National Spirits (`spirit_grid`, hiding `spirit_grid_over_defined`).
    b.hidden.insert("spirit_grid_over_defined".into());
    let spirits = build_spirit_entries(ui, world, country_state);
    if !spirits.is_empty() {
        b.grid_items.insert("spirit_grid".into(), spirits);
    }

    // 3. Party Popularity Legend (`parties_grid` -> `political_party_info_entry`).
    let parties = build_party_entries(ui, world, tag, country_state, state);
    b.grid_items.insert("parties_grid".into(), parties);

    // 4. Laws & Advisors (`idea_categories_grid` -> `country_politics_idea_category_entry`).
    let categories = build_idea_category_entries(ui, world, country_state, panel);
    b.grid_items
        .insert("idea_categories_grid".into(), categories);
    if panel.picker_slot.is_none() && panel.scroll_y > 0.0 {
        b.scroll_offsets
            .insert("idea_categories_grid".into(), (0.0, panel.scroll_y));
    }

    b
}

fn focus_tooltip(
    ui: &Ui,
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
) -> (String, Vec<String>) {
    if let Some(fid) = country_state.and_then(|s| s.focus.as_deref()) {
        let focus_def = world.focus_db.focus(fid);
        let fname = ui
            .loc
            .get(fid)
            .map(str::to_string)
            .unwrap_or_else(|| pretty_id(fid));
        let cost_days = focus_def
            .and_then(|f| f.cost)
            .unwrap_or(10)
            .max(1) as f64
            * FOCUS_POINT_DAYS;
        let progress = country_state.map(|s| s.focus_progress).unwrap_or(0.0);
        (
            fname,
            vec![
                format!("Progress: {progress:.0} / {cost_days:.0} days"),
                "Click to open National Focus tree".into(),
            ],
        )
    } else {
        (
            "Select a National Focus".into(),
            vec!["Click to open National Focus tree".into()],
        )
    }
}

fn build_spirit_entries(
    ui: &Ui,
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
) -> Vec<GridEntrySpec> {
    let Some(st) = country_state else {
        return Vec::new();
    };
    let template = if ui.gui.windows.contains_key("spirit_idea_entry") {
        "spirit_idea_entry"
    } else {
        "idea_entry"
    };
    st.ideas
        .iter()
        .map(String::as_str)
        .filter(|id| !is_law_idea(id) && !is_advisor_idea(world, Some(st), id))
        .take(6)
        .map(|spirit_id| {
            let mut eb = GuiBindings::default();
            let sprite = resolve_idea_sprite(ui, world, Some(st), spirit_id)
                .unwrap_or_else(|| "GFX_idea_unknown".into());
            eb.sprites.insert("icon".into(), sprite);
            let title = idea_display_name(ui, spirit_id);
            let desc_key = format!("{spirit_id}_desc");
            let body = match ui.loc.get(&desc_key) {
                Some(d) if !d.is_empty() => vec![d.to_string()],
                _ => vec![format!("National Spirit ({spirit_id})")],
            };
            eb.tooltips.insert("icon".into(), (title, body));
            GridEntrySpec {
                template: template.into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect()
}

fn build_party_entries(
    ui: &Ui,
    _world: &cw_world::World,
    tag: &str,
    country_state: Option<&cw_world::CountryState>,
    state: &UiViewState,
) -> Vec<GridEntrySpec> {
    let ruling = if !state.ruling_ideology.is_empty() {
        state.ruling_ideology.as_str()
    } else {
        country_state
            .and_then(|s| s.politics.as_ref())
            .map(|p| p.ruling_party.as_str())
            .unwrap_or("neutrality")
    };

    IDEOLOGIES
        .iter()
        .map(|&(ideol, _)| {
            let pct = country_state
                .and_then(|s| s.popularities.get(ideol).copied())
                .or_else(|| {
                    state
                        .popularities
                        .iter()
                        .find(|(k, _)| k == ideol)
                        .map(|(_, v)| f64::from(*v))
                })
                .unwrap_or(0.0);
            let party_key = format!("{tag}_{ideol}_party");
            let party_name = ui
                .loc
                .get(&party_key)
                .or_else(|| ui.loc.get(ideol))
                .map(str::to_string)
                .unwrap_or_else(|| pretty_id(ideol));

            let mut eb = GuiBindings::default();
            eb.texts
                .insert("name".into(), format!("{party_name} ({pct:.0}%)"));
            if ideol != ruling {
                eb.hidden.insert("leading_pol_party_bg".into());
            }
            GridEntrySpec {
                template: "political_party_info_entry".into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect()
}

fn build_idea_category_entries(
    ui: &Ui,
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    panel: &PoliticsPanelState,
) -> Vec<GridEntrySpec> {
    let categories: &[(&str, &str, u32, &[&str])] = &[
        (
            "government",
            "Laws & Government",
            0,
            &["mobilization_laws", "trade_laws", "economy"],
        ),
        (
            "political_advisor",
            "Political Advisors",
            1,
            &["political_advisor"],
        ),
    ];

    categories
        .iter()
        .map(|&(loc_key, fallback_title, icon_frame, slots)| {
            let mut cat_b = GuiBindings::default();
            let title = ui
                .loc
                .get(loc_key)
                .map(str::to_string)
                .unwrap_or_else(|| fallback_title.to_string());
            cat_b.texts.insert("name".into(), title);
            cat_b.frames.insert("category_icon".into(), icon_frame);

            let slot_entries: Vec<GridEntrySpec> = slots
                .iter()
                .map(|&slot| {
                    let current = current_idea_for_slot(world, country_state, slot);
                    let mut sb = GuiBindings::default();
                    sb.click_ids
                        .insert("add_idea_button".into(), format!("pol_slot:{slot}"));
                    if let Some(ref cur_id) = current {
                        if let Some(sprite) =
                            resolve_idea_sprite(ui, world, country_state, cur_id)
                        {
                            sb.sprites.insert("add_idea_button".into(), sprite);
                        }
                    }
                    // Show glow only when this slot's picker is actively open; hide unused trait overlay.
                    if panel.picker_slot.as_deref() != Some(slot) {
                        sb.hidden.insert("idea_alert_glow".into());
                    }
                    sb.hidden.insert("idea_traits".into());

                    let slot_title = slot_display_name(ui, slot);
                    let cur_label = current
                        .as_deref()
                        .map(|id| idea_display_name(ui, id))
                        .unwrap_or_else(|| "Empty".to_string());
                    sb.tooltips.insert(
                        "add_idea_button".into(),
                        (
                            slot_title,
                            vec![
                                format!("Current: {cur_label}"),
                                format!("Click to change (cost shown in picker)"),
                            ],
                        ),
                    );
                    GridEntrySpec {
                        template: "political_idea_entry".into(),
                        pos_override: None,
                        bindings: sb,
                    }
                })
                .collect();

            cat_b.grid_items.insert("ideas_grid".into(), slot_entries);
            GridEntrySpec {
                template: "country_politics_idea_category_entry".into(),
                pos_override: None,
                bindings: cat_b,
            }
        })
        .collect()
}

fn tint_party_color_blocks(screen: &mut Screen) {
    let mut party_idx = 0usize;
    for w in &screen.widgets {
        if w.name == "color_block" {
            if let Some(&(_, rgba)) = IDEOLOGIES.get(party_idx) {
                for &qi in &w.quads {
                    if let Some(q) = screen.quads.get_mut(qi) {
                        q.color = rgba;
                    }
                }
            }
            party_idx += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stamp_political_ideas_window(
    screen: &mut Screen,
    ui: &Ui,
    world: &cw_world::World,
    tag: &str,
    state: &UiViewState,
    slot: &str,
    scroll_y: f32,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) {
    let Some(win) = ui.gui.windows.get("political_ideas_window") else {
        return;
    };
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let country_state = world.countries.get(tag).and_then(|c| c.state.as_ref());
    let pp = country_state.map(|s| s.political_power).unwrap_or(0.0);
    let options = options_for_slot(world, country_state, slot);
    let current = current_idea_for_slot(world, country_state, slot);

    let mut pb = GuiBindings::default();
    pb.texts
        .insert("title".into(), slot_display_name(ui, slot));
    pb.click_ids
        .insert("close".into(), "pol_picker_close".into());
    pb.hidden.insert("box_list".into());
    if let Some(ref cur_id) = current {
        pb.texts.insert(
            "switch".into(),
            format!("Current: {}", idea_display_name(ui, cur_id)),
        );
    } else {
        pb.hidden.insert("switch".into());
    }
    if scroll_y > 0.0 {
        pb.scroll_offsets
            .insert("box_grid".into(), (0.0, scroll_y));
    }

    let mut unaffordable_ids: Vec<String> = Vec::new();
    let entries: Vec<GridEntrySpec> = options
        .iter()
        .map(|(idea_id, fallback_name)| {
            let is_active = current.as_deref() == Some(idea_id.as_str());
            let cost = idea_cost(world, slot, idea_id);
            let affordable = pp >= cost && !is_active;
            let click_id = format!("pol_pick:{slot}:{idea_id}");
            if !affordable && !is_active {
                unaffordable_ids.push(click_id.clone());
            }

            let label = ui
                .loc
                .get(idea_id)
                .map(str::to_string)
                .unwrap_or_else(|| fallback_name.clone());
            let icon = resolve_idea_sprite(ui, world, country_state, idea_id)
                .unwrap_or_else(|| "GFX_idea_unknown".into());
            let traits_str = if is_active {
                "§GActive§!".to_string()
            } else {
                advisor_traits_summary(ui, world, country_state, idea_id)
            };
            let cost_str = if is_active {
                "Active".to_string()
            } else {
                format!("{cost:.0}")
            };

            let mut eb = GuiBindings::default();
            eb.sprites.insert("icon".into(), icon);
            eb.texts.insert("name".into(), label.clone());
            eb.texts.insert("traits".into(), traits_str);
            eb.texts.insert("cost".into(), cost_str);
            // Only bind a click target for options the player can afford.
            if affordable {
                eb.click_ids.insert("idea_entry_bg".into(), click_id);
            }
            eb.frames
                .insert("idea_entry_bg".into(), if is_active { 1 } else { 0 });
            eb.hidden.insert("stats".into());
            eb.hidden.insert("idea_traits".into());

            let status_line = if is_active {
                "Currently active".to_string()
            } else if affordable {
                format!("Cost: {cost:.0} Political Power")
            } else {
                format!("Requires {cost:.0} Political Power (have {pp:.0})")
            };
            eb.tooltips
                .insert("idea_entry_bg".into(), (label, vec![status_line]));

            GridEntrySpec {
                template: "political_selectable_idea_entry_grid".into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect();
    pb.grid_items.insert("box_grid".into(), entries);

    // Position `political_ideas_window` at `(546, 78)` (clamped on narrow viewports),
    // compensating for the `.gui`'s own `show_position = { x = 540 y = 80 }`.
    // Ensure `parent_rect.0 + parent_rect.2 >= vw` and `parent_rect.1 + parent_rect.3 >= vh`
    // so `Screen::stamp_template`'s internal viewport never clips the right column of `box_grid`.
    let target_x = 546.0_f32.min((vw - 500.0).max(0.0));
    let target_y = 78.0_f32.min((vh - 590.0).max(0.0));
    let ((show_x, _), (show_y, _)) = win.position_raw();
    let ox = target_x - show_x as f32;
    let oy = target_y - show_y as f32;
    let parent_rect = (
        ox,
        oy,
        (vw - ox).max(target_x + 500.0 - ox),
        (vh - oy).max(target_y + 590.0 - oy),
    );
    let start_idx = screen.widgets.len();
    screen.stamp_template(
        ui,
        "political_ideas_window",
        parent_rect,
        None,
        state,
        &pb,
        sink,
    );

    // Apply HOI4 grayscale disabled state (`state = 4`, `desat = 1.0`) to unaffordable options.
    if !unaffordable_ids.is_empty() {
        let to_disable: Vec<usize> = screen
            .widgets
            .iter()
            .enumerate()
            .skip(start_idx)
            .filter_map(|(i, w)| {
                if unaffordable_ids.iter().any(|id| id == w.action_key()) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        for idx in to_disable {
            screen.set_widget_state(idx, 4);
        }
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
    /// `days_remove` from the decision data (duration of the active effect).
    pub days_remove: u32,
    /// Remaining days of an active decision, if it is currently running.
    pub active_days_left: Option<u32>,
    /// Remaining days of a re-enable cooldown, if one is running.
    pub cooldown_days_left: Option<u32>,
    /// Why the decision cannot be taken (shown in the tooltip).
    pub reason: Option<String>,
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

/// Build the interactive Decisions panel [`Screen`] from the real shipped
/// `countrydecisionview` window, stamping `category_header`, `decision_item`,
/// and `category_end` entries inside `decision_grid`.
pub fn build_decisions_screen(
    ui: &Ui,
    rows: &[DecisionRowData],
    panel: &DecisionsPanelState,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let mut bindings = GuiBindings::default();
    if panel.scroll_y > 0.0 {
        bindings
            .scroll_offsets
            .insert("decision_grid".into(), (0.0, panel.scroll_y));
    }

    // Group rows by category while preserving first-seen category order.
    let mut groups: Vec<(&str, Vec<&DecisionRowData>)> = Vec::new();
    for row in rows {
        if let Some((_, bucket)) = groups
            .iter_mut()
            .find(|(cat, _)| *cat == row.category.as_str())
        {
            bucket.push(row);
        } else {
            groups.push((row.category.as_str(), vec![row]));
        }
    }

    let mut entries: Vec<GridEntrySpec> = Vec::new();
    let mut disabled_ids: Vec<String> = Vec::new();

    for (cat, items) in groups {
        let mut hdr_b = GuiBindings::default();
        let cat_label = ui
            .loc
            .get(cat)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if cat.contains(' ') || cat.chars().any(|c| c.is_uppercase()) {
                    cat.to_string()
                } else {
                    pretty_id(cat)
                }
            });
        hdr_b.texts.insert("name_text".into(), cat_label);
        hdr_b.hidden.insert("track_decisions_checkbox".into());
        let cat_icon = format!("GFX_decision_category_{cat}");
        if ui.gfx.sprites.contains_key(&cat_icon) {
            hdr_b.sprites.insert("icon".into(), cat_icon);
        }
        entries.push(GridEntrySpec {
            template: "category_header".into(),
            pos_override: None,
            bindings: hdr_b,
        });

        for row in items {
            let mut db = GuiBindings::default();
            let dname = ui
                .loc
                .get(&row.name)
                .map(str::to_string)
                .unwrap_or_else(|| row.name.clone());
            let cost_timer = if let Some(d) = row.active_days_left {
                format!("{d}d")
            } else if let Some(d) = row.cooldown_days_left {
                format!("CD {d}d")
            } else {
                format!("{:.0}", row.pp_cost)
            };
            let click_id = format!("decision_take:{}", row.id);
            if !row.can_take {
                disabled_ids.push(click_id.clone());
            }

            db.texts.insert("name_text".into(), dname.clone());
            db.texts
                .insert("cost_and_timer_text".into(), cost_timer.clone());
            // Bind the click target here; disabled entries are stripped of it
            // (and made non-interactive) after stamping.
            db.click_ids.insert("btn_select".into(), click_id);
            db.frames
                .insert("btn_select".into(), if row.can_take { 1 } else { 0 });
            db.frames.insert(
                "btn_bg".into(),
                if row.active_days_left.is_some() { 1 } else { 0 },
            );

            let dec_icon = format!("GFX_decision_{}", row.id);
            if ui.gfx.sprites.contains_key(&dec_icon) {
                db.sprites.insert("icon".into(), dec_icon);
            }

            // Active progress uses the decision's real `days_remove`; a re-enable
            // cooldown is drawn on the separate "bad" bar.
            if let Some(d) = row.active_days_left {
                db.shown.insert("btn_progress_good".into());
                let total = row.days_remove.max(1) as f32;
                db.fills.insert(
                    "btn_progress_good".into(),
                    (1.0 - (d as f32 / total).clamp(0.0, 1.0)).clamp(0.05, 1.0),
                );
            } else {
                db.hidden.insert("btn_progress_good".into());
            }
            if let Some(d) = row.cooldown_days_left {
                db.shown.insert("btn_progress_bad".into());
                let total = row.days_remove.max(d).max(1) as f32;
                db.fills.insert(
                    "btn_progress_bad".into(),
                    (1.0 - (d as f32 / total).clamp(0.0, 1.0)).clamp(0.05, 1.0),
                );
            } else {
                db.hidden.insert("btn_progress_bad".into());
            }
            db.hidden.insert("target_flag".into());
            db.hidden.insert("target_flag_frame".into());
            db.hidden.insert("track_decision_checkbox".into());

            let status = if let Some(d) = row.active_days_left {
                format!("Active ({d} of {} days remaining)", row.days_remove.max(d))
            } else if let Some(d) = row.cooldown_days_left {
                format!("Cooldown ({d} days remaining)")
            } else if row.can_take {
                format!("Cost: {:.0} Political Power — Click to enact", row.pp_cost)
            } else {
                row.reason
                    .clone()
                    .unwrap_or_else(|| format!("Unavailable (cost: {:.0} PP)", row.pp_cost))
            };
            db.tooltips.insert("btn_select".into(), (dname, vec![status]));

            entries.push(GridEntrySpec {
                template: "decision_item".into(),
                pos_override: None,
                bindings: db,
            });
        }

        entries.push(GridEntrySpec {
            template: "category_end".into(),
            pos_override: None,
            bindings: GuiBindings::default(),
        });
    }

    if !entries.is_empty() {
        bindings.grid_items.insert("decision_grid".into(), entries);
    }

    let state = UiViewState::default();
    let mut screen = Screen::load_with_bindings(
        ui,
        "countrydecisionview",
        (0.0, 0.0, vw, vh),
        &state,
        &bindings,
        sink,
    )
    .unwrap_or(Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    });

    // Apply HOI4 grayscale disabled state (`state = 4`, `desat = 1.0`) to unavailable decisions.
    if !disabled_ids.is_empty() {
        let to_disable: Vec<usize> = screen
            .widgets
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                if disabled_ids.iter().any(|id| id == w.action_key()) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        for idx in to_disable {
            screen.set_widget_state(idx, 4);
            if let Some(w) = screen.widgets.get_mut(idx) {
                // A disabled row must not remain a click target.
                w.click_id = None;
                w.is_button = false;
            }
        }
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

fn is_advisor_idea(
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    id: &str,
) -> bool {
    if FALLBACK_ADVISORS.iter().any(|(k, _)| *k == id) {
        return true;
    }
    let Some(st) = country_state else {
        return false;
    };
    for cid in &st.roster {
        if let Some(ch) = world.characters.get(cid) {
            for role in &ch.roles {
                if role.kind == "advisor"
                    && role.slot.as_deref() == Some("political_advisor")
                    && role.idea_token.as_deref().unwrap_or(ch.id.as_str()) == id
                {
                    return true;
                }
            }
        }
    }
    false
}

fn options_for_slot(
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    slot: &str,
) -> Vec<(String, String)> {
    // Primary source: the shipped `common/ideas` catalog for this game root.
    let idea_db = cached_idea_db(&world.game_dir);
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(ideas) = idea_db.get(slot) {
        for idea in ideas {
            out.push((idea.name.clone(), pretty_id(&idea.name)));
        }
    }
    match slot {
        // Roster-driven advisor fallback when the idea DB has no entries.
        "political_advisor" if out.is_empty() => {
            if let Some(st) = country_state {
                for cid in &st.roster {
                    if let Some(ch) = world.characters.get(cid) {
                        for role in &ch.roles {
                            if role.kind == "advisor"
                                && role.slot.as_deref() == Some("political_advisor")
                            {
                                let token =
                                    role.idea_token.clone().unwrap_or_else(|| ch.id.clone());
                                let label = if ch.name.is_empty() {
                                    pretty_id(&token)
                                } else {
                                    ch.name.clone()
                                };
                                if !out.iter().any(|(id, _)| id == &token) {
                                    out.push((token, label));
                                }
                            }
                        }
                    }
                }
            }
            if out.is_empty() {
                out = FALLBACK_ADVISORS
                    .iter()
                    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                    .collect();
            }
        }
        // No idea DB: keep the static law ladders usable.
        "economy" if out.is_empty() => {
            out = ECONOMY_LAWS
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        }
        "trade_laws" if out.is_empty() => {
            out = TRADE_LAWS
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        }
        "mobilization_laws" if out.is_empty() => {
            out = MOBILIZATION_LAWS
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        }
        _ => {}
    }
    out
}

/// Political-power cost of `idea_id` in `slot`, read from the loaded idea DB.
/// Falls back to the historical 150 PP only when the idea is unknown.
fn idea_cost(world: &cw_world::World, slot: &str, idea_id: &str) -> f64 {
    cached_idea_db(&world.game_dir)
        .get(slot)
        .and_then(|ideas| ideas.iter().find(|i| i.name == idea_id))
        .and_then(|i| i.cost)
        .map(|c| c.max(0) as f64)
        .unwrap_or(LAW_PP_COST)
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

fn resolve_idea_sprite(
    ui: &Ui,
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    idea_id: &str,
) -> Option<String> {
    let direct = format!("GFX_idea_{idea_id}");
    if ui.gfx.sprites.contains_key(&direct) {
        return Some(direct);
    }
    if let Some(st) = country_state {
        for cid in &st.roster {
            if let Some(ch) = world.characters.get(cid) {
                let matches_idea = ch.id == idea_id
                    || ch
                        .roles
                        .iter()
                        .any(|r| r.idea_token.as_deref() == Some(idea_id));
                if matches_idea {
                    for role_key in ["civilian", "army", "navy"] {
                        if let Some(spr) = ch
                            .portraits
                            .get(role_key)
                            .and_then(|m| m.get("small"))
                            .filter(|s| ui.gfx.sprites.contains_key(*s))
                        {
                            return Some(spr.clone());
                        }
                    }
                }
            }
        }
    }
    None
}

fn resolve_leader_portrait(
    ui: &Ui,
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    ruling_ideology: &str,
) -> Option<String> {
    let st = country_state?;
    let mut fallback: Option<String> = None;
    for cid in &st.roster {
        let Some(ch) = world.characters.get(cid) else {
            continue;
        };
        let leader_role = ch.roles.iter().find(|r| r.kind == "country_leader");
        let Some(role) = leader_role else {
            continue;
        };
        let portrait = ch
            .portraits
            .get("civilian")
            .and_then(|m| m.get("large"))
            .or_else(|| ch.portraits.values().find_map(|m| m.get("large")))
            .filter(|s| ui.gfx.sprites.contains_key(*s))
            .cloned();
        if let Some(p) = portrait {
            if !ruling_ideology.is_empty()
                && role
                    .ideology
                    .as_deref()
                    .map(|i| i.contains(ruling_ideology))
                    .unwrap_or(false)
            {
                return Some(p);
            }
            if fallback.is_none() {
                fallback = Some(p);
            }
        }
    }
    fallback
}

fn advisor_traits_summary(
    ui: &Ui,
    world: &cw_world::World,
    country_state: Option<&cw_world::CountryState>,
    idea_id: &str,
) -> String {
    let Some(st) = country_state else {
        return String::new();
    };
    for cid in &st.roster {
        if let Some(ch) = world.characters.get(cid) {
            for role in &ch.roles {
                if role.kind == "advisor"
                    && role.idea_token.as_deref().unwrap_or(ch.id.as_str()) == idea_id
                    && !role.traits.is_empty()
                {
                    return role
                        .traits
                        .iter()
                        .take(2)
                        .map(|t| {
                            ui.loc
                                .get(t)
                                .map(str::to_string)
                                .unwrap_or_else(|| pretty_id(t))
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                }
            }
        }
    }
    String::new()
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

fn slot_display_name(ui: &Ui, slot: &str) -> String {
    if let Some(loc) = ui.loc.get(slot) {
        return loc.to_string();
    }
    POLITICS_SLOTS
        .iter()
        .find(|(id, _)| *id == slot)
        .map(|(_, label)| (*label).to_string())
        .unwrap_or_else(|| pretty_id(slot))
}

#[allow(dead_code)]
fn synthesize_view_state(ui: &Ui, world: &cw_world::World, tag: &str) -> UiViewState {
    let mut state = UiViewState {
        player_tag: tag.to_string(),
        ..Default::default()
    };
    if let Some(country) = world.countries.get(tag) {
        state.country_name = country.name.clone();
        if let Some(cs) = country.state.as_ref() {
            state.political_power = cs.political_power as f32;
            if let Some(pol) = cs.politics.as_ref() {
                state.ruling_ideology = pol.ruling_party.clone();
                state.elections_text = if pol.elections_allowed == Some(true) {
                    "Elections allowed".into()
                } else {
                    "No elections".into()
                };
            }
            state.popularities = cs
                .popularities
                .iter()
                .map(|(k, v)| (k.clone(), *v as f32))
                .collect();
            for cid in &cs.roster {
                if let Some(ch) = world.characters.get(cid) {
                    if ch.roles.iter().any(|r| r.kind == "country_leader") {
                        state.leader_name = ui
                            .loc
                            .get(&ch.name)
                            .map(str::to_string)
                            .unwrap_or_else(|| ch.name.clone());
                        break;
                    }
                }
            }
        }
    }
    state
}

#[allow(dead_code)]
fn find_widget_rect(screen: &Screen, name: &str) -> Option<(f32, f32, f32, f32)> {
    screen
        .widgets
        .iter()
        .find(|w| w.name == name)
        .map(|w| w.rect)
}

#[allow(dead_code)]
fn clamp_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32)) -> [u32; 4] {
    let x0 = rect.0.max(0.0).min(viewport.0);
    let y0 = rect.1.max(0.0).min(viewport.1);
    let x1 = (rect.0 + rect.2.max(0.0)).max(x0).min(viewport.0);
    let y1 = (rect.1 + rect.3.max(0.0)).max(y0).min(viewport.1);
    [
        x0.floor() as u32,
        y0.floor() as u32,
        (x1 - x0).ceil().max(1.0) as u32,
        (y1 - y0).ceil().max(1.0) as u32,
    ]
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::{TexId, TexKey};
    use cw_ui::Rgba;
    use cw_world::{Country, CountryState, PoliticsState, World};
    use std::collections::HashMap;
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};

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

    fn write_tga(path: &Path, w: u16, h: u16, rgba: [u8; 4]) {
        let mut buf = vec![
            0,
            0,
            2,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            (w & 0xff) as u8,
            (w >> 8) as u8,
            (h & 0xff) as u8,
            (h >> 8) as u8,
            32,
            0x20,
        ];
        for _ in 0..(w as usize * h as usize) {
            buf.extend_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
        }
        std::fs::write(path, buf).unwrap();
    }

    /// Build a self-contained test `Ui` with faithful mini `.gui`/`.gfx`/BMFont
    /// definitions for `countrypoliticsview`, `political_ideas_window`, and
    /// `countrydecisionview` (runs without `HOI4_DIR`).
    fn make_test_ui(tag: &str) -> (PathBuf, Ui) {
        let root = std::env::temp_dir().join(format!(
            "cw_gui_panel_pol_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let iface = root.join("interface");
        let gfx_dir = root.join("gfx").join("interface");
        let font_dir = root.join("gfx").join("fonts");
        std::fs::create_dir_all(&iface).unwrap();
        std::fs::create_dir_all(&gfx_dir).unwrap();
        std::fs::create_dir_all(&font_dir).unwrap();

        write_tga(&gfx_dir.join("bg.tga"), 32, 32, [40, 44, 52, 255]);
        write_tga(&gfx_dir.join("btn.tga"), 53, 53, [80, 90, 100, 255]);
        write_tga(&gfx_dir.join("strip4.tga"), 120, 24, [180, 160, 80, 255]);
        write_tga(&gfx_dir.join("strip2.tga"), 462, 74, [70, 80, 90, 255]);
        write_tga(&gfx_dir.join("pbar_bg.tga"), 237, 6, [30, 30, 30, 255]);
        write_tga(&gfx_dir.join("pbar_fill.tga"), 237, 6, [60, 180, 70, 255]);

        let mut fnt = String::from(
            "info face=\"hoi_18mbs\" size=14\ncommon lineHeight=16 base=12\npage id=0 file=\"f.tga\"\nchars count=95\n",
        );
        for ch in 32u32..127u32 {
            let w = if ch == 32 { 0 } else { 6 };
            let h = if ch == 32 { 0 } else { 10 };
            let _ = writeln!(
                &mut fnt,
                "char id={ch} x=0 y=0 width={w} height={h} xoffset=0 yoffset=0 xadvance=6 page=0"
            );
        }
        std::fs::write(font_dir.join("f.fnt"), fnt).unwrap();
        write_tga(&font_dir.join("f.tga"), 8, 8, [255, 255, 255, 255]);

        let gfx_src = r#"
            bitmapfonts = {
                bitmapfont = { name = "hoi_16mbs" path = "gfx/fonts/f" color = 0xffffffff }
                bitmapfont = { name = "hoi_18mbs" path = "gfx/fonts/f" color = 0xffffffff }
                bitmapfont = { name = "hoi_18b"   path = "gfx/fonts/f" color = 0xffffffff }
                bitmapfont = { name = "hoi_20b"   path = "gfx/fonts/f" color = 0xffffffff }
                bitmapfont = { name = "hoi_36header" path = "gfx/fonts/f" color = 0xffffffff }
            }
            spriteTypes = {
                corneredTileSpriteType = {
                    name = "GFX_tiled_plain_bg"
                    textureFile = "gfx/interface/bg.tga"
                    borderSize = { x = 4 y = 4 }
                    size = { x = 32 y = 32 }
                    tilingCenter = yes
                }
                spriteType = { name = "GFX_add_national_goal_button" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_goal_unknown" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_idea_unknown" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_idea_general_staff" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_idea_partial_economic_mobilisation" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_add_pol_idea_button" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_pol_party_colour" texturefile = "gfx/interface/bg.tga" }
                spriteType = { name = "GFX_leading_pol_party_bg" texturefile = "gfx/interface/bg.tga" }
                spriteType = { name = "GFX_idea_categories" texturefile = "gfx/interface/strip4.tga" noOfFrames = 4 }
                spriteType = { name = "GFX_idea_entry_bg_2" texturefile = "gfx/interface/strip2.tga" noOfFrames = 2 }
                spriteType = { name = "GFX_closebutton" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_category_header_bg" texturefile = "gfx/interface/bg.tga" }
                spriteType = { name = "GFX_category_end_bg" texturefile = "gfx/interface/bg.tga" }
                spriteType = { name = "GFX_decision_item_bg" texturefile = "gfx/interface/strip4.tga" noOfFrames = 3 }
                spriteType = { name = "GFX_decision_unknown" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_decision_select_icon_strip" texturefile = "gfx/interface/strip4.tga" noOfFrames = 4 }
                progressbartype = {
                    name = "GFX_activegoal_progress"
                    textureFile1 = "gfx/interface/pbar_fill.tga"
                    textureFile2 = "gfx/interface/pbar_bg.tga"
                    size = { x = 237 y = 6 }
                    horizontal = yes
                }
                progressbartype = {
                    name = "GFX_decision_item_progress_good"
                    textureFile1 = "gfx/interface/pbar_fill.tga"
                    textureFile2 = "gfx/interface/pbar_bg.tga"
                    size = { x = 502 y = 10 }
                    horizontal = yes
                }
            }
        "#;
        std::fs::write(iface.join("test.gfx"), gfx_src).unwrap();

        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "countrypoliticsview"
                    position = { x = -606 y = 78 }
                    show_position = { x = 0 y = 78 }
                    size = { width = 550 height = 640 }
                    background = { name = "Background" quadTextureSprite = "GFX_tiled_plain_bg" }
                    buttonType = { name = "close_button" position = { x = -42 y = 9 } quadTextureSprite = "GFX_closebutton" Orientation = "UPPER_RIGHT" }
                    containerWindowType = {
                        name = "active_goal"
                        position = { x = 179 y = 48 }
                        size = { width = 330 height = 80 }
                        buttonType = { name = "add_national_goal_button" position = { x = 100 y = 7 } spriteType = "GFX_add_national_goal_button" }
                        iconType = { name = "pol_power_icon" position = { x = 105 y = 55 } spriteType = "GFX_goal_unknown" }
                        instantTextboxType = { name = "focus_cost" position = { x = 132 y = 60 } font = "hoi_18mbs" text = "0" maxWidth = 80 maxHeight = 20 }
                        iconType = { name = "goal_icon" position = { x = 47 y = 48 } centerposition = yes spriteType = "GFX_goal_unknown" }
                        instantTextboxType = { name = "title" position = { x = 128 y = 34 } font = "hoi_18mbs" text = "POLITICS_ACTIVE_GOAL" maxWidth = 200 maxHeight = 20 }
                        iconType = { name = "progress" position = { x = 112 y = 72 } spriteType = "GFX_activegoal_progress" }
                        iconType = { name = "progress_frame" position = { x = 110 y = 72 } spriteType = "GFX_goal_unknown" }
                    }
                    containerWindowType = {
                        name = "national_spirit"
                        position = { x = 81 y = 153 }
                        size = { width = 360 height = 90 }
                        containerWindowType = {
                            name = "national_spirit_container"
                            position = { x = 99 y = 16 }
                            size = { width = 364 height = 74 }
                            gridboxtype = { name = "spirit_grid" position = { x = 1 y = 2 } size = { width = 354 height = 68 } slotsize = { width = 59 height = 68 } max_slots = { x = 6 y = 1 } format = "UPPER_LEFT" }
                            gridboxtype = { name = "spirit_grid_over_defined" position = { x = 10 y = 1 } size = { width = 330 height = 68 } slotsize = { width = 33 height = 34 } max_slots_horizontal = 10 }
                        }
                    }
                    containerWindowType = {
                        name = "chart_explanation"
                        position = { x = 18 y = 116 }
                        size = { width = 330 height = 70 }
                        gridBoxType = { name = "parties_grid" position = { x = 260 y = 184 } size = { width = 100%% height = 100%% } slotsize = { width = 230 height = 16 } format = "UPPER_LEFT" }
                    }
                    containerWindowType = {
                        name = "ideas"
                        position = { x = 0 y = 380 }
                        size = { width = 550 height = 260 }
                        gridBoxType = { name = "idea_categories_grid" position = { x = 17 y = 0 } size = { width = 530 height = 260 } slotsize = { width = 64 height = 106 } max_slots_horizontal = 1 format = "UPPER_LEFT" }
                    }
                }
                containerWindowType = {
                    name = "spirit_idea_entry"
                    size = { width = 60 height = 68 }
                    iconType = { name = "icon" quadTextureSprite = "GFX_idea_unknown" orientation = "CENTER" centerPosition = yes }
                }
                containerWindowType = {
                    name = "political_party_info_entry"
                    size = { width = 330 height = 18 }
                    iconType = { name = "leading_pol_party_bg" position = { x = 60 y = 5 } spriteType = "GFX_leading_pol_party_bg" }
                    iconType = { name = "color_block" position = { x = 64 y = 6 } spriteType = "GFX_pol_party_colour" }
                    instantTextboxType = { name = "name" position = { x = 82 y = 4 } font = "hoi_16mbs" text = "party" maxWidth = 175 maxHeight = 18 }
                }
                containerWindowType = {
                    name = "country_politics_idea_category_entry"
                    size = { width = 550 height = 100 }
                    iconType = { name = "category_icon" spriteType = "GFX_idea_categories" position = { x = 4 y = 8 } }
                    instantTextboxType = { name = "name" position = { x = 70 y = 14 } font = "hoi_20b" text = "Government" maxWidth = 300 maxHeight = 20 }
                    gridboxtype = { name = "ideas_grid" position = { x = 17 y = 46 } size = { width = 500 height = 64 } slotsize = { width = 80 height = 64 } max_slots = { x = 7 y = 1 } format = "UPPER_LEFT" }
                }
                containerWindowType = {
                    name = "political_idea_entry"
                    size = { width = 53 height = 53 }
                    iconType = { name = "idea_alert_glow" position = { x = 0 y = 0 } spriteType = "GFX_goal_unknown" }
                    buttonType = { name = "add_idea_button" position = { x = 0 y = 0 } spriteType = "GFX_add_pol_idea_button" }
                    iconType = { name = "idea_traits" position = { x = 43 y = 46 } spriteType = "GFX_goal_unknown" }
                }
                containerWindowType = {
                    name = "political_ideas_window"
                    position = { x = -356 y = 80 }
                    show_position = { x = 540 y = 80 }
                    size = { width = 500 height = 590 }
                    background = { name = "Background" quadTextureSprite = "GFX_tiled_plain_bg" }
                    instantTextboxType = { name = "title" position = { x = 0 y = 4 } font = "hoi_20b" text = "Laws" maxWidth = 450 maxHeight = 20 }
                    instantTextboxType = { name = "switch" position = { x = 0 y = 26 } font = "hoi_18b" text = "" maxWidth = 450 maxHeight = 20 }
                    buttonType = { name = "close" position = { x = -50 y = 5 } quadTextureSprite = "GFX_closebutton" Orientation = "UPPER_RIGHT" }
                    containerWindowType = {
                        name = "ideas"
                        position = { x = 0 y = 50 }
                        size = { width = 500 height = 540 }
                        containerWindowType = {
                            name = "grid"
                            position = { x = 0 y = 0 }
                            size = { width = 500 height = 536 }
                            gridBoxType = { name = "box_grid" position = { x = 10 y = 10 } size = { width = 500 height = 1 } slotsize = { width = 231 height = 74 } max_slots_horizontal = 2 add_horizontal = yes format = "UPPER_LEFT" }
                            gridBoxType = { name = "box_list" position = { x = 10 y = 10 } size = { width = 500 height = 1 } slotsize = { width = 462 height = 74 } add_horizontal = no }
                        }
                    }
                }
                containerWindowType = {
                    name = "political_selectable_idea_entry_grid"
                    size = { width = 231 height = 74 }
                    background = { name = "idea_entry_bg" position = { x = 3 y = 0 } spriteType = "GFX_idea_entry_bg_2" }
                    iconType = { name = "icon" position = { x = 42 y = 38 } spriteType = "GFX_idea_unknown" centerposition = yes alwaystransparent = yes }
                    iconType = { name = "idea_traits" position = { x = 53 y = 51 } spriteType = "GFX_goal_unknown" }
                    containerWindowType = {
                        name = "traits_container"
                        position = { x = 76 y = 0 }
                        size = { width = 170 height = 74 }
                        instantTextboxType = { name = "name" position = { x = 0 y = 10 } font = "hoi_18mbs" text = "" maxWidth = 150 maxHeight = 16 }
                        instantTextboxType = { name = "traits" position = { x = 0 y = 28 } font = "hoi_16mbs" text = "" maxWidth = 140 maxHeight = 20 }
                    }
                    instantTextboxType = { name = "cost" position = { x = 80 y = 47 } font = "hoi_16mbs" text = "" maxWidth = 142 maxHeight = 14 format = right }
                    instantTextboxType = { name = "stats" position = { x = 300 y = 32 } font = "hoi_16mbs" text = "" maxWidth = 100 maxHeight = 14 }
                }
                containerWindowType = {
                    name = "countrydecisionview"
                    position = { x = -606 y = 78 }
                    show_position = { x = 0 y = 78 }
                    size = { width = 550 height = 640 }
                    background = { name = "Background" quadTextureSprite = "GFX_tiled_plain_bg" }
                    buttonType = { name = "close_button" position = { x = -43 y = 9 } quadTextureSprite = "GFX_closebutton" Orientation = "UPPER_RIGHT" }
                    containerWindowType = {
                        name = "decision_grid_container"
                        position = { x = 5 y = 45 }
                        size = { width = 540 height = 580 }
                        gridboxtype = { name = "decision_grid" position = { x = 9 y = 0 } size = { width = 502 height = 580 } slotsize = { width = 502 height = 1 } max_slots_horizontal = 1 }
                    }
                }
                containerWindowType = {
                    name = "category_header"
                    size = { width = 3 height = 58 }
                    buttonType = { name = "icon_header_bg" position = { x = -4 y = 8 } spriteType = "GFX_category_header_bg" }
                    iconType = { name = "icon" position = { x = 10 y = 16 } spriteType = "GFX_decision_unknown" }
                    instantTextboxType = { name = "name_text" position = { x = 74 y = 26 } font = "hoi_20b" text = "" maxWidth = 365 maxHeight = 40 format = center }
                    buttonType = { name = "track_decisions_checkbox" position = { x = 447 y = 26 } quadTextureSprite = "GFX_closebutton" }
                }
                containerWindowType = {
                    name = "decision_item"
                    size = { width = 100% height = 41 }
                    iconType = { name = "btn_bg" position = { x = 0 y = 0 } spriteType = "GFX_decision_item_bg" }
                    iconType = { name = "btn_progress_good" position = { x = 9 y = 28 } spriteType = "GFX_decision_item_progress_good" }
                    iconType = { name = "btn_progress_bad" position = { x = 9 y = 28 } spriteType = "GFX_decision_item_progress_good" }
                    iconType = { name = "icon" position = { x = 30 y = 19 } spriteType = "GFX_decision_unknown" centerposition = yes }
                    instantTextboxType = { name = "name_text" position = { x = 63 y = 2 } font = "hoi_16mbs" text = "" maxWidth = 330 maxHeight = 32 }
                    iconType = { name = "target_flag" position = { x = 32 y = 17 } spriteType = "GFX_decision_unknown" }
                    iconType = { name = "target_flag_frame" position = { x = 30 y = 15 } spriteType = "GFX_decision_unknown" }
                    instantTextboxType = { name = "cost_and_timer_text" position = { x = 112 y = 9 } font = "hoi_16mbs" text = "" maxWidth = 320 maxHeight = 32 format = right }
                    buttonType = { name = "track_decision_checkbox" position = { x = 437 y = 7 } quadTextureSprite = "GFX_closebutton" }
                    buttonType = { name = "btn_select" position = { x = 465 y = 6 } spriteType = "GFX_decision_select_icon_strip" frame = 2 }
                }
                containerWindowType = {
                    name = "category_end"
                    size = { width = 3 height = 20 }
                    iconType = { name = "icon_end_bg" position = { x = 0 y = 0 } spriteType = "GFX_category_end_bg" }
                }
            }
        "#;
        std::fs::write(iface.join("test.gui"), gui_src).unwrap();

        let ui = Ui::load(&root).expect("Ui::load");
        (root, ui)
    }

    fn sample_world() -> World {
        let mut world = World::default();
        let mut cs = CountryState::default();
        cs.political_power = 200.0;
        cs.focus = Some("GER_rhineland".into());
        cs.focus_progress = 21.0;
        cs.politics = Some(PoliticsState {
            ruling_party: "fascism".into(),
            elections_allowed: Some(false),
            ..Default::default()
        });
        cs.popularities.insert("democratic".into(), 20.0);
        cs.popularities.insert("communism".into(), 10.0);
        cs.popularities.insert("fascism".into(), 60.0);
        cs.popularities.insert("neutrality".into(), 10.0);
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

    fn assert_no_homebrew_solid(sink: &MockSink) {
        for key in sink.map.keys() {
            if let TexKey::Sprite(s) = key {
                assert!(
                    !s.contains("__white_1x1__") && !s.contains("__cw_solid_white__"),
                    "homebrew solid box texture found: {s}"
                );
            }
        }
    }

    #[test]
    fn politics_click_routing_and_picker_toggle() {
        let mut st = PoliticsPanelState::default();
        assert_eq!(
            handle_politics_click("pol_open_focus", &mut st),
            PoliticsAction::OpenFocusTree
        );
        assert_eq!(
            handle_politics_click("pol_slot:economy", &mut st),
            PoliticsAction::OpenSlotPicker("economy".into())
        );
        assert_eq!(st.picker_slot.as_deref(), Some("economy"));
        assert_eq!(
            handle_politics_click("pol_slot:economy", &mut st),
            PoliticsAction::CloseSlotPicker
        );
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
        assert_eq!(
            handle_politics_click("pol_picker_close", &mut st),
            PoliticsAction::CloseSlotPicker
        );
        assert_eq!(
            handle_politics_click("close_button", &mut st),
            PoliticsAction::Close
        );
    }

    #[test]
    fn build_politics_screen_and_picker_templates() {
        let (root, ui) = make_test_ui("build_pol");
        let world = sample_world();
        let state = synthesize_view_state(&ui, &world, "GER");
        let mut sink = MockSink::default();
        let panel = PoliticsPanelState {
            picker_slot: Some("economy".into()),
            scroll_y: 0.0,
        };
        let screen = build_politics_screen(
            &ui,
            &world,
            "GER",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 720.0),
            &mut sink,
        )
        .expect("build_politics_screen");
        assert!(screen.dirty);
        assert!(screen.text_quads > 0);
        assert_no_homebrew_solid(&sink);

        // Verify real shipped template roots were stamped.
        for tpl in [
            "spirit_idea_entry",
            "political_party_info_entry",
            "country_politics_idea_category_entry",
            "political_idea_entry",
            "political_ideas_window",
            "political_selectable_idea_entry_grid",
        ] {
            assert!(
                screen.widgets.iter().any(|w| w.name == tpl),
                "missing stamped template {tpl}"
            );
        }
        assert!(
            !screen
                .widgets
                .iter()
                .any(|w| w.name == "spirit_grid_over_defined")
        );

        // Verify semantic click IDs are hit-testable buttons inside viewport.
        for key in [
            "pol_open_focus",
            "pol_slot:mobilization_laws",
            "pol_slot:trade_laws",
            "pol_slot:economy",
            "pol_slot:political_advisor",
            "pol_picker_close",
            "pol_pick:economy:war_economy",
        ] {
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == key)
                .unwrap_or_else(|| panic!("missing click_id {key}"));
            assert!(w.is_button, "{key} should be clickable");
            assert!(w.rect.0 >= 0.0 && w.rect.0 + w.rect.2 <= 1280.0);
            assert!(w.rect.1 >= 0.0 && w.rect.1 + w.rect.3 <= 720.0);
        }

        // Without active focus, progress bar and cost widgets are hidden.
        let mut world_no_focus = sample_world();
        world_no_focus.countries.get_mut("GER").unwrap().state.as_mut().unwrap().focus = None;
        let screen_nf = build_politics_screen(
            &ui,
            &world_no_focus,
            "GER",
            &state,
            &PoliticsPanelState::default(),
            (0.0, 0.0, 1280.0, 720.0),
            &mut sink,
        )
        .expect("build_politics_screen no focus");
        assert!(!screen_nf.widgets.iter().any(|w| w.name == "progress"));
        assert!(!screen_nf.widgets.iter().any(|w| w.name == "progress_frame"));
        assert!(!screen_nf.widgets.iter().any(|w| w.name == "focus_cost"));
        assert!(!screen_nf.widgets.iter().any(|w| w.name == "pol_power_icon"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn append_politics_interactive_stamps_real_templates() {
        let (root, ui) = make_test_ui("append_pol");
        let world = sample_world();
        let state = synthesize_view_state(&ui, &world, "GER");
        let mut sink = MockSink::default();
        let mut screen =
            Screen::load(&ui, "countrypoliticsview", (0.0, 0.0, 1280.0, 720.0), &state, &mut sink)
                .expect("Screen::load");
        let panel = PoliticsPanelState {
            picker_slot: Some("economy".into()),
            scroll_y: 0.0,
        };
        append_politics_interactive(&mut screen, &ui, &world, "GER", &panel, (1280.0, 720.0), &mut sink);
        assert!(screen.dirty);
        assert_no_homebrew_solid(&sink);

        for key in [
            "pol_open_focus",
            "pol_slot:economy",
            "pol_slot:trade_laws",
            "pol_slot:mobilization_laws",
            "pol_slot:political_advisor",
            "pol_pick:economy:war_economy",
        ] {
            let w = screen
                .widgets
                .iter()
                .find(|w| w.action_key() == key)
                .unwrap_or_else(|| panic!("missing {key}"));
            assert!(w.is_button);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn politics_advisor_picker_reads_country_roster() {
        let (root, ui) = make_test_ui("advisor_roster");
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
        world
            .countries
            .get_mut("GER")
            .unwrap()
            .state
            .as_mut()
            .unwrap()
            .roster
            .push("GER_hjalmar_schacht".into());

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
            .find(|w| w.action_key() == "pol_pick:political_advisor:GER_hjalmar_schacht")
            .expect("roster advisor pick row");
        assert!(w.is_button);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn decisions_click_routing_and_dimmed_rows() {
        assert_eq!(
            handle_decisions_click("decision_take:war_bonds"),
            DecisionsAction::TakeDecision("war_bonds".into())
        );
        assert_eq!(handle_decisions_click("decision_take:"), DecisionsAction::None);
        assert_eq!(handle_decisions_click("close_button"), DecisionsAction::Close);

        let (root, ui) = make_test_ui("decisions");
        let mut sink = MockSink::default();
        let rows = vec![
            DecisionRowData {
                id: "war_bonds".into(),
                category: "economy_decisions".into(),
                name: "War Bonds".into(),
                pp_cost: 50.0,
                can_take: true,
                days_remove: 0,
                active_days_left: None,
                cooldown_days_left: None,
                reason: None,
            },
            DecisionRowData {
                id: "mefo_bills".into(),
                category: "economy_decisions".into(),
                name: "MEFO Bills".into(),
                pp_cost: 100.0,
                can_take: false,
                days_remove: 45,
                active_days_left: Some(45),
                cooldown_days_left: None,
                reason: Some("Active (45d remaining)".into()),
            },
        ];
        let screen =
            build_decisions_screen(&ui, &rows, &DecisionsPanelState::default(), (1280.0, 720.0), &mut sink);
        assert_no_homebrew_solid(&sink);
        assert!(screen.widgets.iter().any(|w| w.name == "category_header"));
        assert!(screen.widgets.iter().any(|w| w.name == "decision_item"));
        assert!(screen.widgets.iter().any(|w| w.name == "category_end"));
        assert!(!screen.widgets.iter().any(|w| w.name == "target_flag"));
        assert!(!screen.widgets.iter().any(|w| w.name == "target_flag_frame"));
        assert!(!screen.widgets.iter().any(|w| w.name == "track_decision_checkbox"));

        let b1 = screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "decision_take:war_bonds")
            .expect("war_bonds");
        // Disabled rows carry no click target (defect: they used to stay clickable).
        assert!(!screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "decision_take:mefo_bills"));
        let b2 = screen
            .widgets
            .iter()
            .find(|w| w.name == "btn_select" && w.state == 4)
            .expect("mefo_bills disabled row");
        assert_eq!(b1.state, 0);
        assert_eq!(b2.state, 4);
        assert_eq!(screen.quads[b2.quads[0]].desat, 1.0);
        assert!(b2.rect.1 > b1.rect.1);
        let hit = screen
            .button_at(b1.rect.0 + 4.0, b1.rect.1 + 4.0)
            .expect("hit war_bonds");
        assert_eq!(
            handle_decisions_click(screen.widgets[hit].action_key()),
            DecisionsAction::TakeDecision("war_bonds".into())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn real_hoi4_politics_and_decisions_templates() {
        let Some(hoi4_dir) = std::env::var_os("HOI4_DIR") else {
            return;
        };
        let game_dir = PathBuf::from(hoi4_dir);
        if !game_dir.join("interface").join("countrypoliticsview.gui").is_file() {
            return;
        }
        let ui = Ui::load(&game_dir).expect("Ui::load real HOI4");
        let world = sample_world();
        let state = synthesize_view_state(&ui, &world, "GER");
        let mut sink = MockSink::default();

        // 1. Politics + Picker on real `countrypoliticsview.gui` + `frontendgamesetupview.gui`.
        let pol_panel = PoliticsPanelState {
            picker_slot: Some("economy".into()),
            scroll_y: 0.0,
        };
        let pol = build_politics_screen(
            &ui,
            &world,
            "GER",
            &state,
            &pol_panel,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        )
        .expect("real countrypoliticsview");
        assert!(pol.quads.len() > 20);
        assert!(pol.text_quads > 0);
        assert_no_homebrew_solid(&sink);
        for tpl in [
            "spirit_idea_entry",
            "political_party_info_entry",
            "country_politics_idea_category_entry",
            "political_idea_entry",
            "political_ideas_window",
            "political_selectable_idea_entry_grid",
        ] {
            assert!(
                pol.widgets.iter().any(|w| w.name == tpl),
                "real HOI4 politics missing stamped template {tpl}"
            );
        }
        for key in [
            "pol_open_focus",
            "pol_slot:mobilization_laws",
            "pol_slot:trade_laws",
            "pol_slot:economy",
            "pol_slot:political_advisor",
            "pol_picker_close",
            "pol_pick:economy:war_economy",
        ] {
            assert!(
                pol.widgets.iter().any(|w| w.action_key() == key && w.is_button),
                "real HOI4 politics missing clickable {key}"
            );
        }

        // 2. Decisions on real `countrydecisionview.gui`.
        let rows = vec![
            DecisionRowData {
                id: "war_bonds".into(),
                category: "economy_decisions".into(),
                name: "War Bonds".into(),
                pp_cost: 50.0,
                can_take: true,
                days_remove: 0,
                active_days_left: None,
                cooldown_days_left: None,
                reason: None,
            },
            DecisionRowData {
                id: "mefo_bills".into(),
                category: "economy_decisions".into(),
                name: "MEFO Bills".into(),
                pp_cost: 100.0,
                can_take: false,
                days_remove: 30,
                active_days_left: Some(30),
                cooldown_days_left: None,
                reason: Some("Active (30d remaining)".into()),
            },
        ];
        let dec = build_decisions_screen(
            &ui,
            &rows,
            &DecisionsPanelState::default(),
            (1280.0, 800.0),
            &mut sink,
        );
        assert!(dec.quads.len() > 10);
        assert!(dec.text_quads > 0);
        assert_no_homebrew_solid(&sink);
        for tpl in ["category_header", "decision_item", "category_end"] {
            assert!(
                dec.widgets.iter().any(|w| w.name == tpl),
                "real HOI4 decisions missing stamped template {tpl}"
            );
        }
        let b1 = dec
            .widgets
            .iter()
            .find(|w| w.action_key() == "decision_take:war_bonds")
            .expect("real war_bonds");
        assert!(!dec
            .widgets
            .iter()
            .any(|w| w.action_key() == "decision_take:mefo_bills"));
        let b2 = dec
            .widgets
            .iter()
            .find(|w| w.name == "btn_select" && w.state == 4)
            .expect("real mefo_bills disabled row");
        assert_eq!(b1.state, 0);
        assert_eq!(b2.state, 4);
        assert_eq!(dec.quads[b2.quads[0]].desat, 1.0);
    }
}
