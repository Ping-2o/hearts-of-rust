//! Milestone 2 GUI glue: converts live `WarRuntime` data into map unit/battle
//! displays and combat inspector payloads, and applies interactive deployment,
//! diplomacy, and map unit actions.

use crate::map_units::{
    handle_map_unit_click, MapBattleDisplay, MapDivisionDisplay, MapUnitClickResult, UnitSelection,
};
use crate::mapview::MapView;
use crate::panel_combat::{CombatInspectorData, CombatSideUnitDisplay};
use crate::panel_deployment::DeploymentAction;
use crate::panel_diplomacy::DiplomacyAction;
use crate::screens::Ui;
use crate::terrain::{TerrainData, WATER_HEIGHT};
use cw_world::recruit::{find_template, RecruitmentQueue};
use cw_world::units::{compute_template_stats, Division};

/// Extract ruling ideology string for `tag` (used for HOI4 flag lookup).
fn country_ideology(view: &MapView, tag: &str) -> String {
    view.world
        .countries
        .get(tag)
        .and_then(|c| c.state.as_ref())
        .and_then(|s| s.politics.as_ref())
        .map(|p| p.ruling_party.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "neutrality".to_string())
}

/// Convert a province id into 3D world coordinates `[x, y, z]` using terrain height.
fn province_world_pos(terr: &TerrainData, pid: u32) -> Option<[f32; 3]> {
    let c = terr.centroids.get(pid as usize).copied()?;
    if c == (0.0, 0.0) {
        return None;
    }
    let h = terr.height_at(c.0 as u32, c.1 as u32);
    Some([c.0, h.max(WATER_HEIGHT) + 0.6, c.1])
}

/// Build live map unit counter displays and battle bubbles from `view.war`.
pub fn build_map_displays(
    view: &MapView,
    terr: &TerrainData,
) -> (Vec<MapDivisionDisplay>, Vec<MapBattleDisplay>) {
    let player = view.player_tag();
    let mut divs = Vec::with_capacity(view.war.units.divisions.len());
    for d in &view.war.units.divisions {
        if !view.is_division_visible_to_player(d) {
            continue;
        }
        let Some(world_pos) = province_world_pos(terr, d.province) else {
            continue;
        };
        let is_friendly = d.owner == player;
        let is_hostile = view.war.diplo.are_at_war(player, &d.owner);
        let move_path_world: Vec<[f32; 3]> = d
            .path
            .iter()
            .filter_map(|&pid| province_world_pos(terr, pid))
            .collect();
        let org_ratio = if d.max_org > 0.0 {
            (d.org / d.max_org).clamp(0.0, 1.0)
        } else {
            0.0
        };
        divs.push(MapDivisionDisplay {
            id: d.id,
            owner: d.owner.clone(),
            ideology: country_ideology(view, &d.owner),
            name: d.name.clone(),
            province: d.province,
            world_pos,
            org_ratio,
            strength_ratio: d.strength.clamp(0.0, 1.0),
            move_path_world,
            is_friendly,
            is_hostile,
            in_combat: d.in_combat.is_some(),
        });
    }

    let mut battles = Vec::with_capacity(view.war.combat.battles.len());
    for b in &view.war.combat.battles {
        let Some(world_pos) = province_world_pos(terr, b.province) else {
            continue;
        };
        battles.push(MapBattleDisplay {
            battle_id: b.id,
            province: b.province,
            world_pos,
            attacker_tag: b.attacker_tag.clone(),
            defender_tag: b.defender_tag.clone(),
            progress: b.progress,
            player_is_attacker: b.attacker_tag == player,
        });
    }

    (divs, battles)
}

/// Build [`CombatInspectorData`] for a currently active battle id.
pub fn build_combat_inspector_data(
    view: &MapView,
    ui: &Ui,
    battle_id: u32,
) -> Option<CombatInspectorData> {
    let b = view
        .war
        .combat
        .battles
        .iter()
        .find(|b| b.id == battle_id)?;
    let province_name = view
        .state_info_for_province(b.province)
        .map(|st| {
            ui.loc
                .get(&st.name)
                .map(str::to_string)
                .unwrap_or(st.name)
        })
        .unwrap_or_else(|| format!("Province {}", b.province));

    let map_unit = |c: &cw_combat::manager::Combatant| CombatSideUnitDisplay {
        div_id: c.div_id,
        name: c.name.clone(),
        owner: c.owner.clone(),
        org_ratio: if c.max_org > 0.0 {
            (c.org / c.max_org).clamp(0.0, 1.0)
        } else {
            0.0
        },
        strength_ratio: if c.max_hp > 0.0 {
            (c.strength / c.max_hp).clamp(0.0, 1.0)
        } else {
            0.0
        },
        soft_attack: c.stats.soft_attack,
        defense: c.stats.defense,
        breakthrough: c.stats.breakthrough,
        in_frontline: c.in_frontline,
    };

    Some(CombatInspectorData {
        battle_id: b.id,
        province_name,
        terrain: b.terrain.clone(),
        attacker_tag: b.attacker_tag.clone(),
        defender_tag: b.defender_tag.clone(),
        attacker_ideology: country_ideology(view, &b.attacker_tag),
        defender_ideology: country_ideology(view, &b.defender_tag),
        combat_width: b.combat_width,
        progress: b.progress,
        attackers: b.attackers.iter().map(map_unit).collect(),
        defenders: b.defenders.iter().map(map_unit).collect(),
    })
}

/// Apply a [`DeploymentAction`] onto `view.war.queues` (and spawn early-deployed units).
pub fn apply_deployment_action(action: DeploymentAction, view: &mut MapView, tag: &str) -> bool {
    let default_prov = capital_province(view, tag);
    match action {
        DeploymentAction::TrainTemplate(tmpl) => {
            let q = view
                .war
                .queues
                .entry(tag.to_string())
                .or_insert_with(RecruitmentQueue::new);
            q.add_line(tmpl, 1, Some(default_prov));
            true
        }
        DeploymentAction::RemoveLine(line_id) => {
            if let Some(q) = view.war.queues.get_mut(tag) {
                q.remove_line(line_id);
            }
            true
        }
        DeploymentAction::ChangeCount { line_id, delta } => {
            if let Some(q) = view.war.queues.get_mut(tag) {
                q.set_count(line_id, delta);
            }
            true
        }
        DeploymentAction::ForceDeploy(line_id) => {
            let ready = view
                .war
                .queues
                .get_mut(tag)
                .and_then(|q| q.force_deploy_early(&view.world, tag, line_id, default_prov));
            if let Some(dep) = ready {
                let stats = find_template(&view.world, &dep.owner, &dep.template)
                    .map(|t| compute_template_stats(t, &view.world));
                let (speed_kmh, max_org, max_mp) = stats
                    .map(|s| (s.speed_kmh, s.max_org, s.max_manpower))
                    .unwrap_or((4.0, 60.0, dep.manpower.max(1000)));
                view.war.units.spawn_division(Division {
                    id: 0,
                    owner: dep.owner.clone(),
                    name: format!("{} {}", dep.owner, dep.template),
                    template: dep.template,
                    province: dep.province,
                    org: max_org * 0.5,
                    max_org,
                    strength: 1.0,
                    manpower: dep.manpower.max(1),
                    max_manpower: max_mp.max(dep.manpower.max(1)),
                    equipment_fill: dep.equipment_fill,
                    speed_kmh,
                    experience: dep.experience,
                    path: Vec::new(),
                    move_progress_hours: 0.0,
                    move_required_hours: 0.0,
                    in_combat: None,
                    retreating: false,
                });
            }
            true
        }
        DeploymentAction::PickLocation(_) => true,
        DeploymentAction::Close | DeploymentAction::None => false,
    }
}

/// Apply a [`DiplomacyAction`] onto `view.war.diplo` (flagging `map_dirty` on annexation).
pub fn apply_diplomacy_action(action: DiplomacyAction, view: &mut MapView, tag: &str) -> bool {
    match action {
        DiplomacyAction::JustifyWargoal(target) => {
            if let Err(e) = view
                .war
                .diplo
                .start_justify_wargoal(&mut view.world, tag, &target)
            {
                eprintln!("JustifyWargoal failed: {e}");
            }
            true
        }
        DiplomacyAction::DeclareWar(target) => {
            if let Err(e) = view.war.diplo.declare_war(&mut view.world, tag, &target) {
                eprintln!("DeclareWar failed: {e}");
            }
            true
        }
        DiplomacyAction::CallAlly(ally) => {
            let war_id = view
                .war
                .diplo
                .wars
                .iter()
                .find(|w| {
                    w.active
                        && (w.attackers.iter().any(|t| t == tag)
                            || w.defenders.iter().any(|t| t == tag))
                })
                .map(|w| w.id);
            if let Some(wid) = war_id {
                if let Err(e) = view.war.diplo.call_ally(&view.world, wid, tag, &ally) {
                    eprintln!("CallAlly failed: {e}");
                }
            }
            true
        }
        DiplomacyAction::OfferPeace(loser) => {
            match view.war.diplo.offer_peace(
                &mut view.world,
                tag,
                &loser,
                &mut view.war.units.province_controllers,
            ) {
                Ok(rep) => {
                    if !rep.annexed_states.is_empty() {
                        view.war.map_dirty = true;
                    }
                }
                Err(e) => eprintln!("OfferPeace failed: {e}"),
            }
            true
        }
        DiplomacyAction::SelectCountry(_) | DiplomacyAction::BackToList => true,
        DiplomacyAction::Close | DiplomacyAction::None => false,
    }
}

/// Handle a left-click on the projected map-units overlay (`map_unit_stack:*` or `map_battle:*`).
pub fn handle_overlay_click(
    action_key: &str,
    divs: &[MapDivisionDisplay],
    sel: &mut UnitSelection,
    shift: bool,
) -> MapUnitClickResult {
    handle_map_unit_click(action_key, divs, sel, shift)
}

fn capital_province(view: &MapView, tag: &str) -> u32 {
    if let Some(cap_sid) = view.world.countries.get(tag).and_then(|c| c.capital) {
        if let Some(st) = view.world.states.get(&cap_sid) {
            if let Some(&pid) = st.provinces.first() {
                if pid > 0 {
                    return pid as u32;
                }
            }
        }
    }
    view.war
        .units
        .province_controllers
        .iter()
        .find(|(_, ctrl)| ctrl.as_str() == tag)
        .map(|(&pid, _)| pid)
        .unwrap_or(1)
}
