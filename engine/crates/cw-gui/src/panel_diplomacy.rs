//! Interactive Diplomacy (`countrydiplomacyview`) panel rendered exclusively from
//! shipped Clausewitz `.gui` windows and entry templates
//! (`diplomacy_country_list_country_entry`, `diplomacy_action_entry`,
//! `relation_strip_view`) via [`Screen::load_with_bindings`].

use crate::screens::{GridEntrySpec, GuiBindings, Screen, TextureSink, Ui, UiViewState};
use cw_world::diplomacy::DiplomacyState;
use cw_world::{Country, World};
use std::collections::HashSet;

/// Transient UI state for the interactive `countrydiplomacyview` panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiplomacyPanelState {
    pub selected_tag: Option<String>,
    pub scroll_y: f32,
}

/// Semantic action emitted when clicking a widget inside `countrydiplomacyview`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiplomacyAction {
    None,
    SelectCountry(String),
    BackToList,
    JustifyWargoal(String),
    DeclareWar(String),
    CallAlly(String),
    OfferPeace(String),
    Close,
}

/// Route a clicked widget's `action_key()` inside `countrydiplomacyview` to a
/// [`DiplomacyAction`], updating `panel` navigation state as needed.
pub fn handle_diplomacy_click(
    widget_name: &str,
    panel: &mut DiplomacyPanelState,
) -> DiplomacyAction {
    if widget_name == "diplo_back" || widget_name == "back_button" {
        panel.selected_tag = None;
        panel.scroll_y = 0.0;
        return DiplomacyAction::BackToList;
    }
    if let Some(tag) = widget_name
        .strip_prefix("diplo_sel:")
        .or_else(|| widget_name.strip_prefix("diplo_country:"))
    {
        if !tag.is_empty() {
            panel.selected_tag = Some(tag.to_string());
            panel.scroll_y = 0.0;
            return DiplomacyAction::SelectCountry(tag.to_string());
        }
        return DiplomacyAction::None;
    }
    if let Some(tag) = widget_name.strip_prefix("diplo_justify:") {
        if !tag.is_empty() {
            return DiplomacyAction::JustifyWargoal(tag.to_string());
        }
        return DiplomacyAction::None;
    }
    if let Some(tag) = widget_name.strip_prefix("diplo_war:") {
        if !tag.is_empty() {
            return DiplomacyAction::DeclareWar(tag.to_string());
        }
        return DiplomacyAction::None;
    }
    if let Some(tag) = widget_name.strip_prefix("diplo_call:") {
        if !tag.is_empty() {
            return DiplomacyAction::CallAlly(tag.to_string());
        }
        return DiplomacyAction::None;
    }
    if let Some(tag) = widget_name.strip_prefix("diplo_peace:") {
        if !tag.is_empty() {
            return DiplomacyAction::OfferPeace(tag.to_string());
        }
        return DiplomacyAction::None;
    }
    if contains_ascii_ci(widget_name, b"close") {
        panel.selected_tag = None;
        return DiplomacyAction::Close;
    }
    DiplomacyAction::None
}

/// Build the interactive `countrydiplomacyview` [`Screen`] from the shipped `.gui`
/// window using [`Screen::load_with_bindings`].
///
/// * When `panel.selected_tag` is `None`, displays `country_list` populated with
///   real `diplomacy_country_list_country_entry` templates (`diplo_sel:<TAG>`).
/// * When `panel.selected_tag` is `Some(target)`, displays `country_info` for that
///   nation with real `diplomacy_action_entry` buttons inside `actions_grid`.
#[allow(clippy::too_many_arguments)]
pub fn build_diplomacy_screen(
    ui: &Ui,
    world: &World,
    diplo: &DiplomacyState,
    player_tag: &str,
    state: &UiViewState,
    panel: &DiplomacyPanelState,
    viewport: (f32, f32, f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let mut disabled_ids: Vec<String> = Vec::new();
    let bindings = match panel.selected_tag.as_deref() {
        None => build_country_list_bindings(ui, world, diplo, player_tag, panel),
        Some(target) => build_country_detail_bindings(
            ui,
            world,
            diplo,
            player_tag,
            target,
            panel,
            &mut disabled_ids,
        ),
    };

    let mut screen = Screen::load_with_bindings(
        ui,
        "countrydiplomacyview",
        viewport,
        state,
        &bindings,
        sink,
    )
    .unwrap_or(Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    });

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
        }
    }

    screen.dirty = true;
    screen
}

fn build_country_list_bindings(
    ui: &Ui,
    world: &World,
    diplo: &DiplomacyState,
    player_tag: &str,
    panel: &DiplomacyPanelState,
) -> GuiBindings {
    let mut b = GuiBindings::default();
    b.shown.insert("country_list".into());
    b.hidden.insert("country_info".into());
    b.hidden.insert("intel_ledger_container".into());

    let player_ideol = world
        .countries
        .get(player_tag)
        .map(country_ideology)
        .unwrap_or("neutrality");
    let player_cs = world
        .countries
        .get(player_tag)
        .and_then(|c| c.state.as_ref());
    if !player_tag.is_empty() {
        b.flags.insert(
            "opinion_flag1".into(),
            (player_tag.to_string(), player_ideol.to_string()),
        );
        b.flags.insert(
            "opinion_flag2".into(),
            (player_tag.to_string(), player_ideol.to_string()),
        );
        let player_name = world
            .countries
            .get(player_tag)
            .map(|c| localized_country_name(ui, player_tag, player_ideol, &c.name))
            .unwrap_or_else(|| player_tag.to_string());
        b.texts.insert("player_name".into(), player_name);
    }

    if panel.scroll_y > 0.0 {
        b.scroll_offsets
            .insert("countries_grid".into(), (0.0, panel.scroll_y));
    }

    let owned_tags: HashSet<&str> = world
        .states
        .values()
        .filter_map(|s| s.owner.as_deref())
        .collect();

    struct Row {
        tag: String,
        display_name: String,
        ideology: String,
        ideology_label: String,
        at_war: bool,
        justifying: bool,
        capitulated: bool,
    }

    let mut rows: Vec<Row> = Vec::new();
    for (tag, country) in &world.countries {
        if tag == player_tag {
            continue;
        }
        if !owned_tags.is_empty() && !owned_tags.contains(tag.as_str()) {
            continue;
        }
        let ideology = country_ideology(country).to_string();
        let display_name = localized_country_name(ui, tag, &ideology, &country.name);
        let ideology_label = localized_ideology(ui, &ideology);
        let at_war = diplo.are_at_war(player_tag, tag);
        let justifying = diplo.justification_for(player_tag, tag).is_some();
        let capitulated = diplo.capitulated.contains(tag);
        rows.push(Row {
            tag: tag.clone(),
            display_name,
            ideology,
            ideology_label,
            at_war,
            justifying,
            capitulated,
        });
    }

    // Active wars first, then active justifications, then alphabetical.
    rows.sort_by(|a, b| {
        b.at_war
            .cmp(&a.at_war)
            .then_with(|| b.justifying.cmp(&a.justifying))
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
            .then_with(|| a.tag.cmp(&b.tag))
    });

    let entries: Vec<GridEntrySpec> = rows
        .into_iter()
        .map(|row| {
            let mut eb = GuiBindings::default();
            eb.flags.insert(
                "diplolist_country_flag".into(),
                (row.tag.clone(), row.ideology.clone()),
            );

            let label = if row.at_war {
                format!("§R[WAR]§! {}", row.display_name)
            } else if row.justifying {
                format!("§Y[WG]§! {}", row.display_name)
            } else {
                row.display_name.clone()
            };
            eb.texts.insert("name".into(), label);

            let our_opinion = player_cs
                .and_then(|s| s.opinions.get(&row.tag))
                .copied()
                .unwrap_or(0.0);
            let their_opinion = world
                .countries
                .get(&row.tag)
                .and_then(|c| c.state.as_ref())
                .and_then(|s| s.opinions.get(player_tag))
                .copied()
                .unwrap_or(0.0);
            eb.texts
                .insert("our_opinion".into(), format!("{our_opinion:+.0}"));
            eb.texts
                .insert("their_opinion".into(), format!("{their_opinion:+.0}"));

            eb.click_ids
                .insert("Background".into(), format!("diplo_sel:{}", row.tag));

            let mut tip_lines = vec![
                format!("Tag: {}", row.tag),
                format!("Ideology: {}", row.ideology_label),
            ];
            if row.at_war {
                tip_lines.push("Status: At War".into());
            } else if let Some(j) = diplo.justification_for(player_tag, &row.tag) {
                if j.ready {
                    tip_lines.push("War Goal: Ready".into());
                } else {
                    tip_lines.push(format!(
                        "Justifying War Goal: {}/{} days",
                        j.days_elapsed, j.days_required
                    ));
                }
            }
            if row.capitulated {
                tip_lines.push("Capitulated".into());
            }
            eb.tooltips
                .insert("Background".into(), (row.display_name, tip_lines));

            GridEntrySpec {
                template: "diplomacy_country_list_country_entry".into(),
                pos_override: None,
                bindings: eb,
            }
        })
        .collect();

    b.grid_items.insert("countries_grid".into(), entries);
    b
}

fn build_country_detail_bindings(
    ui: &Ui,
    world: &World,
    diplo: &DiplomacyState,
    player_tag: &str,
    target: &str,
    panel: &DiplomacyPanelState,
    disabled_ids: &mut Vec<String>,
) -> GuiBindings {
    let mut b = GuiBindings::default();
    b.shown.insert("country_info".into());
    b.hidden.insert("country_list".into());
    b.hidden.insert("intel_ledger_container".into());
    // Hide the overlapping Info tab sub-windows while displaying the Relations/Actions tab.
    b.hidden.insert("ideas_info".into());
    b.hidden.insert("trade_info".into());
    b.hidden.insert("estimated_enemy_force_info".into());
    b.hidden.insert("nat_spirit_ideas_grid_over_defined".into());

    let player_ideol = world
        .countries
        .get(player_tag)
        .map(country_ideology)
        .unwrap_or("neutrality");
    let target_country = world.countries.get(target);
    let target_cs = target_country.and_then(|c| c.state.as_ref());
    let target_ideol = target_country
        .map(country_ideology)
        .unwrap_or("neutrality");
    let target_fallback = target_country.map(|c| c.name.as_str()).unwrap_or(target);
    let target_name = localized_country_name(ui, target, target_ideol, target_fallback);
    let target_ideol_label = localized_ideology(ui, target_ideol);

    let at_war = diplo.are_at_war(player_tag, target);
    let same_fac = shares_faction(world, player_tag, target);
    let is_cap = diplo.capitulated.contains(target);
    let justification = diplo.justification_for(player_tag, target);
    let has_ready_wg = diplo.has_ready_wargoal(world, player_tag, target);

    // Flags & portraits.
    b.flags.insert(
        "diplo_country_flag".into(),
        (target.to_string(), target_ideol.to_string()),
    );
    if !player_tag.is_empty() {
        b.flags.insert(
            "our_opinion_left_flag".into(),
            (player_tag.to_string(), player_ideol.to_string()),
        );
    }
    b.flags.insert(
        "their_opinion_left_flag".into(),
        (target.to_string(), target_ideol.to_string()),
    );

    let ideol_sprite = format!("GFX_ideology_{target_ideol}_group");
    if ui.gfx.sprites.contains_key(&ideol_sprite) {
        b.sprites.insert("ideology_icon".into(), ideol_sprite);
    }
    if let Some(portrait) = resolve_leader_portrait(ui, world, target_cs, target_ideol) {
        b.sprites.insert("leader_portrait".into(), portrait);
    }

    // Header & status text bindings.
    let header_name = if is_cap {
        format!("{target_name} (Capitulated)")
    } else if at_war {
        format!("§R[WAR]§! {target_name}")
    } else {
        target_name.clone()
    };
    b.texts.insert("country_name".into(), header_name);
    b.texts
        .insert("faction_name".into(), country_faction_label(world, target));
    b.texts.insert(
        "leader_name".into(),
        resolve_leader_name(ui, world, target_cs),
    );

    let our_opinion = world
        .countries
        .get(player_tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|s| s.opinions.get(target))
        .copied()
        .unwrap_or(0.0);
    let their_opinion = target_cs
        .and_then(|s| s.opinions.get(player_tag))
        .copied()
        .unwrap_or(0.0);
    b.texts
        .insert("our_opinion_value".into(), format!("{our_opinion:+.0}"));
    b.texts
        .insert("their_opinion_value".into(), format!("{their_opinion:+.0}"));

    let stab = target_cs.and_then(|s| s.stability).unwrap_or(0.5) * 100.0;
    let ws = target_cs.and_then(|s| s.war_support).unwrap_or(0.5) * 100.0;
    b.texts.insert("stability_value".into(), format!("{stab:.0}%"));
    b.texts.insert("war_support_value".into(), format!("{ws:.0}%"));

    let war_status = if at_war {
        if is_cap {
            "At War (Capitulated)".to_string()
        } else {
            "At War".to_string()
        }
    } else if let Some(j) = justification {
        if j.ready {
            "War Goal Ready".to_string()
        } else {
            format!("Justifying ({}/{}d)", j.days_elapsed, j.days_required)
        }
    } else if same_fac {
        "Faction Ally".to_string()
    } else {
        "At Peace".to_string()
    };

    b.texts.insert("party_name".into(), target_ideol_label);
    b.texts.insert("ideology_name".into(), war_status);
    let elections = target_cs
        .and_then(|s| s.politics.as_ref())
        .and_then(|p| p.elections_allowed)
        .map(|yes| if yes { "Elections Allowed" } else { "No Elections" })
        .unwrap_or("No Elections");
    b.texts.insert("elections".into(), elections.into());

    let focus_label = target_cs
        .and_then(|s| s.focus.as_deref())
        .map(|f| ui.loc.get(f).map(str::to_string).unwrap_or_else(|| f.to_string()))
        .unwrap_or_else(|| "No Active Focus".to_string());
    b.texts.insert("national_focus_label".into(), focus_label);

    let player_name = world
        .countries
        .get(player_tag)
        .map(|c| localized_country_name(ui, player_tag, player_ideol, &c.name))
        .unwrap_or_else(|| player_tag.to_string());
    b.texts.insert("player_name".into(), player_name);

    // Wire bottom-left `back_button` in `country_info`.
    b.click_ids.insert("back_button".into(), "diplo_back".into());

    if panel.scroll_y > 0.0 {
        b.scroll_offsets
            .insert("actions_grid".into(), (0.0, panel.scroll_y));
    }

    // Populate `relations_grid` with shipped `relation_strip_view` when target is at war.
    let target_enemies = diplo.enemies_of(target);
    if !target_enemies.is_empty() {
        let mut rb = GuiBindings::default();
        if ui.gfx.sprites.contains_key("GFX_relation_war") {
            rb.sprites
                .insert("relation_icon".into(), "GFX_relation_war".into());
        }
        rb.tooltips.insert(
            "diplo_relations_bg".into(),
            (
                "Active Wars".into(),
                vec![format!("At war with: {}", target_enemies.join(", "))],
            ),
        );
        b.grid_items.insert(
            "relations_grid".into(),
            vec![GridEntrySpec {
                template: "relation_strip_view".into(),
                pos_override: None,
                bindings: rb,
            }],
        );
    }

    // Populate `actions_grid` with REAL `diplomacy_action_entry` templates.
    let mut actions: Vec<GridEntrySpec> = Vec::new();
    actions.push(action_entry(
        "Back to Country List",
        "",
        "diplo_back",
        ("Back to Country List".into(), vec!["Return to the diplomatic country list.".into()]),
    ));

    if target != player_tag {
        if !at_war {
            if let Some(j) = justification {
                if !j.ready {
                    let cid = format!("diplo_justify:{target}");
                    disabled_ids.push(cid.clone());
                    actions.push(action_entry(
                        "Justifying War Goal",
                        &format!("{}/{}d", j.days_elapsed, j.days_required),
                        &cid,
                        (
                            "Wargoal Justification in Progress".into(),
                            vec![format!(
                                "{} of {} days completed against {target_name}.",
                                j.days_elapsed, j.days_required
                            )],
                        ),
                    ));
                }
            } else {
                let (days, pp_cost) = diplo.compute_justify_days_and_pp(world, player_tag, target);
                actions.push(action_entry(
                    "Justify War Goal",
                    &format!("{pp_cost:.0} PP"),
                    &format!("diplo_justify:{target}"),
                    (
                        format!("Justify War Goal on {target_name}"),
                        vec![
                            format!("Cost: {pp_cost:.0} Political Power"),
                            format!("Duration: {days} days"),
                        ],
                    ),
                ));
            }

            // War requires a completed (ready) war goal; no-CB declarations are
            // not allowed from the UI.
            if has_ready_wg {
                actions.push(action_entry(
                    "Declare War",
                    "READY",
                    &format!("diplo_war:{target}"),
                    (
                        format!("Declare War on {target_name}"),
                        vec![format!(
                            "Declare war on {target_name} using our ready war goal."
                        )],
                    ),
                ));
            } else {
                // Show a disabled entry so the player understands why it is unavailable.
                let cid = format!("diplo_war:{target}");
                disabled_ids.push(cid.clone());
                actions.push(action_entry(
                    "Declare War",
                    "NO CB",
                    &cid,
                    (
                        format!("Declare War on {target_name}"),
                        vec!["A war goal is required. Justify one first.".into()],
                    ),
                ));
            }
        } else {
            actions.push(action_entry(
                "Call Allies",
                "",
                &format!("diplo_call:{target}"),
                (
                    "Call Allies".into(),
                    vec![format!("Call eligible faction allies into the war against {target_name}.")],
                ),
            ));

            let peace_cid = format!("diplo_peace:{target}");
            let peace_cost = if is_cap { "READY" } else { "WAR" };
            let peace_tip = if is_cap {
                format!("{target_name} has capitulated — conclude peace and annex occupied territory.")
            } else {
                format!("{target_name} has not yet capitulated (capture 80%+ Victory Points).")
            };
            if !is_cap {
                disabled_ids.push(peace_cid.clone());
            }
            actions.push(action_entry(
                "Peace / Annex (if capitulated)",
                peace_cost,
                &peace_cid,
                (format!("Offer Peace to {target_name}"), vec![peace_tip]),
            ));
        }
    }

    b.grid_items.insert("actions_grid".into(), actions);
    b
}

fn action_entry(
    label: &str,
    cost: &str,
    click_id: &str,
    tooltip: (String, Vec<String>),
) -> GridEntrySpec {
    let mut eb = GuiBindings::default();
    eb.texts.insert("name".into(), label.to_string());
    eb.texts.insert("cost".into(), cost.to_string());
    eb.hidden.insert("accept_icon".into());
    eb.click_ids
        .insert("diplo_actions_entry_bg".into(), click_id.to_string());
    eb.tooltips
        .insert("diplo_actions_entry_bg".into(), tooltip);
    GridEntrySpec {
        template: "diplomacy_action_entry".into(),
        pos_override: None,
        bindings: eb,
    }
}

fn country_ideology(country: &Country) -> &str {
    country
        .state
        .as_ref()
        .and_then(|s| s.politics.as_ref())
        .map(|p| p.ruling_party.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("neutrality")
}

fn localized_country_name(ui: &Ui, tag: &str, ideology: &str, fallback_name: &str) -> String {
    if !ideology.is_empty() {
        let key = format!("{tag}_{ideology}");
        if let Some(s) = ui.loc.get(&key) {
            return s.to_string();
        }
    }
    if let Some(s) = ui.loc.get(tag) {
        return s.to_string();
    }
    if !fallback_name.is_empty() {
        return fallback_name.to_string();
    }
    tag.to_string()
}

fn localized_ideology(ui: &Ui, ideology: &str) -> String {
    if let Some(s) = ui.loc.get(ideology) {
        return s.to_string();
    }
    match ideology {
        "democratic" => "Democratic".into(),
        "fascism" => "Fascist".into(),
        "communism" => "Communist".into(),
        "neutrality" => "Non-Aligned".into(),
        other => other.to_string(),
    }
}

fn resolve_leader_name(
    ui: &Ui,
    world: &World,
    country_state: Option<&cw_world::CountryState>,
) -> String {
    let Some(cs) = country_state else {
        return "Unknown Leader".into();
    };
    for cid in &cs.roster {
        if let Some(ch) = world.characters.get(cid) {
            if ch.roles.iter().any(|r| r.kind == "country_leader") {
                return ui
                    .loc
                    .get(&ch.name)
                    .map(str::to_string)
                    .unwrap_or_else(|| ch.name.clone());
            }
        }
    }
    if let Some(l) = cs.created_leaders.first() {
        if let Some(ref name) = l.name {
            return ui
                .loc
                .get(name)
                .map(str::to_string)
                .unwrap_or_else(|| name.clone());
        }
    }
    "Unknown Leader".into()
}

fn resolve_leader_portrait(
    ui: &Ui,
    world: &World,
    country_state: Option<&cw_world::CountryState>,
    ruling_ideology: &str,
) -> Option<String> {
    let cs = country_state?;
    let mut fallback: Option<String> = None;
    for cid in &cs.roster {
        let Some(ch) = world.characters.get(cid) else {
            continue;
        };
        let Some(role) = ch.roles.iter().find(|r| r.kind == "country_leader") else {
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

fn country_faction_label(world: &World, tag: &str) -> String {
    let Some(cs) = world.countries.get(tag).and_then(|c| c.state.as_ref()) else {
        return "No Faction".into();
    };
    if let Some(ref fac) = cs.faction {
        if !fac.is_empty() {
            return fac.clone();
        }
    }
    if let Some(ref leader) = cs.faction_leader {
        if let Some(lfac) = world
            .countries
            .get(leader)
            .and_then(|c| c.state.as_ref())
            .and_then(|s| s.faction.as_ref())
        {
            if !lfac.is_empty() {
                return lfac.clone();
            }
        }
        if !leader.is_empty() {
            return format!("Faction ({leader})");
        }
    }
    "No Faction".into()
}

fn faction_root<'a>(world: &'a World, t: &'a str) -> Option<&'a str> {
    let cs = world.countries.get(t)?.state.as_ref()?;
    if let Some(ref l) = cs.faction_leader {
        if !l.is_empty() {
            return Some(l.as_str());
        }
    }
    if cs.faction.as_ref().is_some_and(|f| !f.is_empty()) {
        return Some(t);
    }
    None
}

fn shares_faction(world: &World, a: &str, b: &str) -> bool {
    match (faction_root(world, a), faction_root(world, b)) {
        (Some(ra), Some(rb)) => ra == rb,
        _ => false,
    }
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
    use cw_world::{CountryState, PoliticsState, State};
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

    fn make_test_ui(tag: &str) -> (PathBuf, Ui) {
        let root = std::env::temp_dir().join(format!(
            "cw_gui_panel_diplo_{}_{}",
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
        write_tga(&gfx_dir.join("btn.tga"), 228, 28, [80, 90, 100, 255]);
        write_tga(&gfx_dir.join("row.tga"), 500, 44, [60, 68, 78, 255]);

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
                bitmapfont = { name = "hoi_36header" path = "gfx/fonts/f" color = 0xffffffff }
            }
            spriteTypes = {
                corneredTileSpriteType = {
                    name = "GFX_tiled_bg"
                    textureFile = "gfx/interface/bg.tga"
                    borderSize = { x = 4 y = 4 }
                    size = { x = 32 y = 32 }
                    tilingCenter = yes
                }
                spriteType = { name = "GFX_diplo_countrylist_entry" texturefile = "gfx/interface/row.tga" }
                spriteType = { name = "GFX_diplo_actions_bg" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_button_221x34" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_closebutton" texturefile = "gfx/interface/btn.tga" }
                spriteType = { name = "GFX_accept_decline_icon" texturefile = "gfx/interface/bg.tga" }
            }
        "#;
        std::fs::write(iface.join("diplo.gfx"), gfx_src).unwrap();

        let gui_src = r#"
            guiTypes = {
                containerWindowType = {
                    name = "countrydiplomacyview"
                    position = { x = 0 y = 78 }
                    size = { width = 550 height = 640 }
                    background = { name = "Background" spriteType = "GFX_tiled_bg" }

                    containerWindowType = {
                        name = "country_info"
                        position = { x = 0 y = 50 }
                        size = { width = 530 height = 580 }
                        instantTextboxType = { name = "country_name" position = { x = 20 y = 5 } font = "hoi_18mbs" text = "" maxWidth = 200 maxHeight = 20 }
                        instantTextboxType = { name = "leader_name" position = { x = 20 y = 30 } font = "hoi_16mbs" text = "" maxWidth = 200 maxHeight = 20 }
                        instantTextboxType = { name = "ideology_name" position = { x = 20 y = 55 } font = "hoi_16mbs" text = "" maxWidth = 200 maxHeight = 20 }
                        gridboxtype = {
                            name = "actions_grid"
                            position = { x = 270 y = 100 }
                            size = { width = 255 height = 400 }
                            slotsize = { width = 255 height = 29 }
                            max_slots_horizontal = 1
                        }
                        buttonType = { name = "back_button" position = { x = 20 y = 520 } quadTextureSprite = "GFX_button_221x34" }
                    }

                    containerWindowType = {
                        name = "country_list"
                        position = { x = 0 y = 50 }
                        size = { width = 530 height = 580 }
                        gridboxtype = {
                            name = "countries_grid"
                            position = { x = 12 y = 10 }
                            size = { width = 510 height = 550 }
                            slotsize = { width = 510 height = 45 }
                            max_slots_horizontal = 1
                        }
                    }

                    containerWindowType = {
                        name = "intel_ledger_container"
                        position = { x = 0 y = 151 }
                        size = { width = 530 height = 400 }
                    }

                    buttonType = { name = "close_button" position = { x = 500 y = 10 } quadTextureSprite = "GFX_closebutton" }
                }

                containerWindowType = {
                    name = "diplomacy_country_list_country_entry"
                    size = { width = 500 height = 44 }
                    background = { name = "Background" spriteType = "GFX_diplo_countrylist_entry" }
                    instantTextboxType = { name = "name" position = { x = 56 y = 6 } font = "hoi_16mbs" text = "" maxWidth = 180 maxHeight = 20 }
                    instantTextboxType = { name = "our_opinion" position = { x = 232 y = 15 } font = "hoi_16mbs" text = "" maxWidth = 50 maxHeight = 20 }
                    instantTextboxType = { name = "their_opinion" position = { x = 292 y = 15 } font = "hoi_16mbs" text = "" maxWidth = 50 maxHeight = 20 }
                }

                containerWindowType = {
                    name = "diplomacy_action_entry"
                    size = { width = 228 height = 28 }
                    buttonType = { name = "diplo_actions_entry_bg" quadTextureSprite = "GFX_diplo_actions_bg" position = { x = 2 y = 0 } }
                    instantTextboxType = { name = "name" position = { x = 8 y = 4 } font = "hoi_18mbs" text = "" maxWidth = 190 maxHeight = 20 alwaystransparent = yes }
                    instantTextboxType = { name = "cost" position = { x = 125 y = 5 } font = "hoi_16mbs" text = "" maxWidth = 100 maxHeight = 20 }
                    iconType = { name = "accept_icon" position = { x = 204 y = 4 } spriteType = "GFX_accept_decline_icon" }
                }
            }
        "#;
        std::fs::write(iface.join("countrydiplomacyview.gui"), gui_src).unwrap();

        let ui = Ui::load(&root).expect("mini diplo Ui::load failed");
        (root, ui)
    }

    fn make_mini_world() -> World {
        let mut world = World::default();
        world.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                state: Some(CountryState {
                    tag: "GER".into(),
                    political_power: 150.0,
                    politics: Some(PoliticsState {
                        ruling_party: "fascism".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        world.countries.insert(
            "POL".into(),
            Country {
                tag: "POL".into(),
                name: "Poland".into(),
                state: Some(CountryState {
                    tag: "POL".into(),
                    political_power: 100.0,
                    politics: Some(PoliticsState {
                        ruling_party: "neutrality".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        world.states.insert(
            64,
            State {
                id: 64,
                owner: Some("GER".into()),
                cores: vec!["GER".into()],
                provinces: vec![6521],
                ..Default::default()
            },
        );
        world.states.insert(
            10,
            State {
                id: 10,
                owner: Some("POL".into()),
                cores: vec!["POL".into()],
                provinces: vec![3544],
                ..Default::default()
            },
        );
        world
    }

    #[test]
    fn click_routing_covers_all_diplomacy_actions() {
        let mut panel = DiplomacyPanelState::default();
        assert_eq!(
            handle_diplomacy_click("diplo_sel:POL", &mut panel),
            DiplomacyAction::SelectCountry("POL".into())
        );
        assert_eq!(panel.selected_tag.as_deref(), Some("POL"));

        assert_eq!(
            handle_diplomacy_click("diplo_justify:POL", &mut panel),
            DiplomacyAction::JustifyWargoal("POL".into())
        );
        assert_eq!(
            handle_diplomacy_click("diplo_war:POL", &mut panel),
            DiplomacyAction::DeclareWar("POL".into())
        );
        assert_eq!(
            handle_diplomacy_click("diplo_call:POL", &mut panel),
            DiplomacyAction::CallAlly("POL".into())
        );
        assert_eq!(
            handle_diplomacy_click("diplo_peace:POL", &mut panel),
            DiplomacyAction::OfferPeace("POL".into())
        );
        assert_eq!(
            handle_diplomacy_click("diplo_back", &mut panel),
            DiplomacyAction::BackToList
        );
        assert_eq!(panel.selected_tag, None);

        panel.selected_tag = Some("FRA".into());
        assert_eq!(
            handle_diplomacy_click("close_button", &mut panel),
            DiplomacyAction::Close
        );
        assert_eq!(panel.selected_tag, None);

        assert_eq!(handle_diplomacy_click("unknown", &mut panel), DiplomacyAction::None);
    }

    #[test]
    fn synthetic_gui_list_and_detail_views() {
        let (root, ui) = make_test_ui("synth");
        let mut world = make_mini_world();
        let mut diplo = DiplomacyState::from_world(&world);
        let state = UiViewState {
            player_tag: "GER".into(),
            ruling_ideology: "fascism".into(),
            ..Default::default()
        };
        let mut sink = MockSink::default();

        // 1. Country list view (`selected_tag: None`).
        let mut panel = DiplomacyPanelState::default();
        let list_screen = build_diplomacy_screen(
            &ui,
            &world,
            &diplo,
            "GER",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        );
        assert!(
            list_screen
                .widgets
                .iter()
                .any(|w| w.action_key() == "diplo_sel:POL" && w.is_button),
            "expected clickable diplo_sel:POL row in country_list"
        );
        assert!(
            !list_screen.widgets.iter().any(|w| w.name == "country_info"),
            "country_info must be hidden in list mode"
        );

        // 2. Detail view at peace (`selected_tag: Some("POL")`).
        panel.selected_tag = Some("POL".into());
        let detail_peace = build_diplomacy_screen(
            &ui,
            &world,
            &diplo,
            "GER",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        );
        assert!(
            !detail_peace.widgets.iter().any(|w| w.name == "country_list"),
            "country_list must be hidden in detail mode"
        );
        assert!(detail_peace
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_back" && w.is_button));
        assert!(detail_peace
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_justify:POL" && w.is_button));
        assert!(detail_peace
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_war:POL" && w.is_button));

        // 3. Detail view at war (`selected_tag: Some("POL")`).
        diplo.declare_war(&mut world, "GER", "POL").unwrap();
        let detail_war = build_diplomacy_screen(
            &ui,
            &world,
            &diplo,
            "GER",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        );
        assert!(detail_war
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_call:POL" && w.is_button));
        assert!(detail_war
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_peace:POL" && w.is_button));
        assert!(!detail_war
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_justify:POL"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn real_hoi4_countrydiplomacyview_list_and_detail() {
        let Some(game_dir) = std::env::var_os("HOI4_DIR").map(PathBuf::from) else {
            return;
        };
        if !game_dir.is_dir() {
            return;
        }
        let ui = Ui::load(&game_dir).expect("Ui::load failed");
        let world = World::load_for_gui(&game_dir).expect("World::load_for_gui failed");
        let diplo = DiplomacyState::from_world(&world);
        assert!(diplo.are_at_war("ITA", "ETH"));

        let state = UiViewState {
            player_tag: "ITA".into(),
            ruling_ideology: "fascism".into(),
            ..Default::default()
        };
        let mut sink = MockSink::default();

        let mut panel = DiplomacyPanelState::default();
        let list_screen = build_diplomacy_screen(
            &ui,
            &world,
            &diplo,
            "ITA",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        );
        assert!(!list_screen.quads.is_empty());
        assert!(list_screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_sel:ETH" && w.is_button));

        panel.selected_tag = Some("ETH".into());
        let detail_screen = build_diplomacy_screen(
            &ui,
            &world,
            &diplo,
            "ITA",
            &state,
            &panel,
            (0.0, 0.0, 1280.0, 800.0),
            &mut sink,
        );
        assert!(!detail_screen.quads.is_empty());
        assert!(detail_screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_back" && w.is_button));
        assert!(detail_screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_call:ETH" && w.is_button));
        assert!(detail_screen
            .widgets
            .iter()
            .any(|w| w.action_key() == "diplo_peace:ETH" && w.is_button));
    }
}
