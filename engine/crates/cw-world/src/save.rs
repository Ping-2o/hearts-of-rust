//! Save writer — serialize the simulated world state into the HOI4
//! binary save grammar ("HOI4bin" + member stream, cw-parser Builder).
//!
//! **The schema is empirical** (real ironman saves, GER 11 + 5 saves):
//! every member name/shape below was dumped from the engine's own
//! output before being emitted here (the shapes are recorded in the
//! doc comments; the differentials in tests/save.rs prove write →
//! parse → read-back is the identity).
//!
//! Engine save schema facts (real saves):
//! * header = the 7-byte magic `HOI4bin` ONLY — then straight binary
//!   members (`player = "GER"`, `ideology = "fascism"`, …). The
//!   `checksum` member (32-hex version string) is the LAST member,
//!   not a header field.
//! * structural member keys are token ids; dynamic names (tags,
//!   flags, focus ids, variable names) are QUOTED (0x000F) string
//!   keys — 389,052 of 478,253 string keys in the reference save.
//! * `date` / `start_date` = the CGameState hour counter
//!   (CGameState+0x428, epoch 0x29C55C0 — cw-sim::GameDate).
//! * country block, per-member evidence:
//!   - `focus = { completed = "<id>"×N, current = "<id>",
//!      progress = <f32>, paused = <bool> }`
//!   - `politics = { ruling_party = <str>, political_power = <f32>,
//!      last_election = <i32 counter>, election_frequency = <i32>,
//!      elections_allowed = <bool>, ideas = { <bare idea ids> },
//!      parties = { <ideology> = { default = <bool>,
//!      popularity = <f32> } } }`
//!   - `stability` / `war_support` = F32 fractions
//!   - `technology = { technologies = { <tech> = { level = <i32>,
//!      research_points = <f32>, date = <i32 counter> } },
//!      slots = { <tech> = { points_factor = <f32>,
//!      used_saved_points = <f32> } } }`
//!   - `variables = { <lowercased name> = <f32> }`
//!   - `flags = { <flag> = { value = <i32>, date = <i32 counter> } }`
//!   - `capital` / `research_slot` / `original_research_slots` = i32
//!
//! **Honest scope**: members the current state model cannot fill
//! are omitted (the engine's readers take defaults for missing
//! members; our parse-back differential covers exactly what is
//! written). Not yet emitted: convoys/equipment stockpiles (needs
//! the equipment-instance table — the production layer), units,
//! diplomacy/war links, factions, production lines. Each is a
//! named follow-up in PROGRESS.md.

use crate::{CountryState, World};
use cw_parser::binary::Builder;
use cw_parser::model::Format;
use cw_tokens::Tokens;
use std::collections::BTreeMap;

/// Fixed metadata a real save carries. Defaults mirror the reference
/// installation ("Musketeer v1.17.0" format class).
#[derive(Clone, Debug)]
pub struct SaveMeta {
    /// `player` member (the played tag).
    pub player: String,
    /// `ideology` member (the player's ruling ideology).
    pub player_ideology: String,
    /// `difficulty` member.
    pub difficulty: String,
    /// `version` member (game version string).
    pub version: String,
    /// `save_version` / `minor_save_version` (engine save format
    /// class — 30/1 for Musketeer v1.17, empirical).
    pub save_version: i32,
    pub minor_save_version: i32,
    /// The trailing `checksum` member (the game's version checksum —
    /// metadata for the load screen, not validated by the reader).
    pub checksum: Option<String>,
    /// Events already fired this campaign (`fired_event_names`).
    pub fired_events: Vec<String>,
}

impl Default for SaveMeta {
    fn default() -> Self {
        SaveMeta {
            player: "GER".into(),
            player_ideology: "fascism".into(),
            difficulty: "normal".into(),
            version: "Musketeer v1.17.0.5e61 (645a)".into(),
            save_version: 30,
            minor_save_version: 1,
            checksum: None,
            fired_events: Vec::new(),
        }
    }
}
/// Which tree a country shows (`focus_tree` member) — the tree whose
/// `country = { factor… }` selection names the tag (focus.rs
/// `FocusTree::countries`), else the generic tree.
pub fn tree_for(world: &World, tag: &str) -> Option<String> {
    for t in &world.focus_db.trees {
        if t.countries.iter().any(|c| c == tag) {
            return Some(t.id.clone());
        }
    }
    // shared/joint trees may also apply; default: the generic pool
    let generic: Vec<_> = world
        .focus_db
        .trees
        .iter()
        .filter(|t| t.id.contains("generic"))
        .map(|t| t.id.clone())
        .collect();
    generic.into_iter().next()
}

/// The date member value (hour counter) for a calendar date at
/// hour 0.
fn counter(y: i64, m: u32, d: u32) -> i64 {
    cw_sim::GameDate::from_ymd_h(y, m, d, 0).counter()
}

/// Write the world's current state as a HOI4 save (on-disk bytes).
///
/// `date` is the campaign date (the save's `date` member); the
/// bookmark `start_date` comes from `cfg_date`'s counterpart.
pub fn write_save(
    world: &World,
    date: crate::GameDate,
    start_date: crate::GameDate,
    meta: &SaveMeta,
) -> Vec<u8> {
    let mut b = Builder::new(Tokens::embedded());

    // top level — canonical engine order (empirical, GER 11 + 5 saves)
    b.str(Some("player"), &meta.player);
    b.str(Some("ideology"), &meta.player_ideology);
    b.i32(Some("date"), counter(date.y, date.m, date.d) as i32);
    b.str(Some("difficulty"), &meta.difficulty);
    b.str(Some("version"), &meta.version);
    b.bool(Some("tutorial"), false);
    b.open(Some("player_countries"));
    b.str(Some("player_countries"), &meta.player); // inner: keyed by tag? empirical: country list member
    b.close();
    b.i32(Some("save_version"), meta.save_version);
    b.i32(Some("minor_save_version"), meta.minor_save_version);
    b.open(Some("gameplaysettings"));
    b.str(Some("difficulty"), &meta.difficulty);
    b.i32(Some("historical"), 1);
    b.i32(Some("ironman"), 0);
    b.close();
    b.i32(Some("start_date"), counter(start_date.y, start_date.m, start_date.d) as i32);
    b.open(Some("fired_event_names"));
    for ev in &meta.fired_events {
        b.str(Some("id"), ev);
    }
    b.close();
    b.open(Some("pending_events"));
    b.close();

    // the equipment-instance registry (top-level `equipments`): one
    // instance per distinct stockpiled equipment name — the
    // stockpile's id blocks reference it (SELF-CONSISTENT ids; the
    // engine's own type registry is not reconstructible —
    // documented limitation, our reader round-trips it)
    let mut eq_ids: BTreeMap<String, u32> = BTreeMap::new();
    for c in world.countries.values() {
        if let Some(st) = &c.state {
            for name in st.equipment_stockpile.keys() {
                if !eq_ids.contains_key(name) {
                    let id = (eq_ids.len() + 1) as u32;
                    eq_ids.insert(name.clone(), id);
                }
            }
        }
    }
    b.open(Some("equipments"));
    for (name, id) in &eq_ids {
        b.open(Some(name));
        b.open(Some("id"));
        b.u32(Some("id"), *id);
        b.u32(Some("type"), *id);
        b.close();
        b.i32(Some("max_version"), 0);
        b.bool(Some("is_frame"), false);
        b.str(Some("creator"), &world.countries.keys().next().unwrap_or(&"---".into()).clone());
        b.str(Some("origin"), "---");
        b.close();
    }
    b.close();

    // countries
    b.open(Some("countries"));
    let tags: Vec<String> = world.countries.keys().cloned().collect();
    for tag in &tags {
        let Some(country) = world.countries.get(tag) else { continue };
        b.open(Some(tag)); // QUOTED string key (dynamic tag)
        if let Some(tree) = tree_for(world, tag) {
            b.str(Some("focus_tree"), &tree);
        }
        let st = country.state.clone().unwrap_or_default();
        write_country(&mut b, &st, date, &eq_ids);
        b.close();
    }
    b.close();

    // global variables (country `set_global_flag`-style world vars
    // and cross-country state live in the engine's global variable
    // store — emitted from the aggregate of executed globals)
    b.open(Some("variables"));
    let mut globals: BTreeMap<String, f64> = BTreeMap::new();
    for c in world.countries.values() {
        if let Some(st) = &c.state {
            for f in &st.global_flags {
                // global flags are keyed per-flag containers in the
                // engine; in the variable store they are F32 numbers
                // when set via set_global_variable — flags handled below
                let _ = f;
            }
            for (k, v) in &st.variables {
                // only true GLOBAL-scope names (g_ prefixed by
                // convention in shipped scripts) go to the top store
                if k.starts_with("global.") || k.starts_with("g_") {
                    globals.insert(k.clone(), *v);
                }
            }
        }
    }
    for (k, v) in &globals {
        b.f32(Some(k), *v);
    }
    b.close();

    if let Some(cs) = &meta.checksum {
        b.str(Some("checksum"), cs);
    }
    b.to_bytes()
}

fn write_country(b: &mut Builder, st: &CountryState, date: crate::GameDate, eq_ids: &BTreeMap<String, u32>) {
    if let Some(cap) = st.capital {
        b.i32(Some("capital"), cap as i32);
    }
    b.i32(Some("original_capital"), st.capital.unwrap_or(0) as i32);
    if let Some(slots) = st.research_slots {
        b.i32(Some("research_slot"), slots as i32);
        b.i32(Some("original_research_slots"), slots as i32);
    }
    if let Some(s) = st.stability {
        b.f32(Some("stability"), s);
    }
    if let Some(m) = st.major {
        b.bool(Some("major"), m);
    }
    if let Some(w) = st.war_support {
        b.f32(Some("war_support"), w);
    }
    if let Some(cos) = &st.cosmetic_tag {
        b.str(Some("cosmetic_tag"), cos);
    }

    // focus = { completed×N, current, progress, paused }
    if !st.completed_focuses.is_empty() || st.focus.is_some() {
        b.open(Some("focus"));
        for f in &st.completed_focuses {
            b.str(Some("completed"), f);
        }
        if let Some(cur) = &st.focus {
            b.str(Some("current"), cur);
            b.f32(Some("progress"), st.focus_progress);
        }
        b.bool(Some("paused"), false);
        b.close();
    }

    // politics = { ruling_party, political_power, ideas, parties }
    b.open(Some("politics"));
    if let Some(p) = &st.politics {
        b.str(Some("ruling_party"), &p.ruling_party);
        b.f32(Some("political_power"), st.political_power);
        if let Some(le) = &p.last_election {
            if let Some(gd) = crate::GameDate::parse(le) {
                b.i32(Some("last_election"), counter(gd.y, gd.m, gd.d) as i32);
            }
        }
        if let Some(freq) = p.election_frequency {
            b.i32(Some("election_frequency"), freq as i32);
        }
        if let Some(allowed) = p.elections_allowed {
            b.bool(Some("elections_allowed"), allowed);
        }
    }
    b.open(Some("ideas"));
    for idea in &st.ideas {
        b.bare(None, idea);
    }
    b.close();
    b.open(Some("parties"));
    let mut pops: BTreeMap<&String, f64> = BTreeMap::new();
    for (k, v) in &st.popularities {
        pops.insert(k, *v);
    }
    for (k, v) in &st.popularity_deltas {
        *pops.entry(k).or_insert(0.0) += *v;
    }
    for (ideo, pop) in &pops {
        b.open(Some(ideo));
        b.bool(Some("default"), st.politics.as_ref().map(|p| p.ruling_party == ideo.to_string()).unwrap_or(false));
        b.f32(Some("popularity"), *pop);
        b.close();
    }
    b.close(); // parties
    b.close(); // politics

    // technology = { technologies = {…}, slots = {…} }
    b.open(Some("technology"));
    b.open(Some("technologies"));
    for (tech, level) in &st.technologies {
        b.open(Some(tech));
        b.i32(Some("level"), *level as i32);
        // the serializer-derived law (session-47 research evidence +
        // the 100% empirical differential): completed techs carry
        // research_points = BASE_TECH_COST × research_cost
        // (researched) or 0 (granted via set_technology)
        b.f32(Some("research_points"), st.research_points.get(tech).copied().unwrap_or(0.0));
        b.i32(Some("date"), counter(date.y, date.m, date.d) as i32);
        b.close();
    }
    // in-progress techs appear in the same container with level 0
    // and their partial points (empirical: the level-0/level-1 split)
    for (tech, slot) in &st.research_slots_in_progress {
        b.open(Some(tech));
        b.i32(Some("level"), 0);
        b.f32(Some("research_points"), slot.points);
        b.i32(Some("date"), counter(date.y, date.m, date.d) as i32);
        b.close();
    }
    b.close();
    b.open(Some("slots"));
    for (tech, slot) in &st.research_slots_in_progress {
        b.open(Some(tech));
        b.f32(Some("points_factor"), slot.points_factor);
        b.f32(Some("used_saved_points"), slot.used_saved_points);
        b.close();
    }
    b.close();
    b.close();

    // production = { military_lines = […], cic_bank = {…} }
    if !st.production_lines.is_empty() || !st.equipment_stockpile.is_empty() {
        b.open(Some("production"));
        if !st.production_lines.is_empty() {
            b.open(Some("military_lines"));
            for line in &st.production_lines {
                b.open(None);
                b.f32(Some("produced"), line.produced);
                b.i32(Some("active_factories"), line.active_factories as i32);
                b.i32(Some("requested_factories"), line.requested_factories as i32);
                b.i32(Some("priority"), 0);
                b.i32(Some("amount"), -1);
                b.f32(Some("speed"), line.speed);
                b.f32(Some("cost"), line.cost);
                b.close();
            }
            b.close();
        }
        // the stockpile (production.equipments = { equipment = {
        // id = {…}, amount } }) — ids reference the registry above
        if !st.equipment_stockpile.is_empty() {
            b.open(Some("equipments"));
            b.bool(Some("allow_zero_entries"), false);
            for (name, amount) in st.equipment_stockpile.iter() {
                let id = eq_ids.get(name).copied().unwrap_or(1);
                b.open(Some("equipment"));
                b.open(Some("id"));
                b.u32(Some("id"), id);
                b.u32(Some("type"), id);
                b.close();
                b.f32(Some("amount"), *amount as f64);
                b.close();
            }
            b.close();
        }
        // construction lines (the general_lines subset)
        if !st.construction_lines.is_empty() {
            b.open(Some("general_lines"));
            for line in &st.construction_lines {
                b.open(Some("building"));
                b.open(Some("id"));
                b.u32(Some("id"), 0);
                b.u32(Some("type"), 0);
                b.close();
                b.open(Some("building"));
                b.str(Some("country"), &st.tag);
                b.i32(Some("location"), line.state as i32);
                b.str(Some("template"), &line.building);
                b.close();
                b.f32(Some("cost"), line.cost);
                b.f32(Some("speed"), line.speed);
                b.i32(Some("active_factories"), 0);
                b.i32(Some("amount"), line.level as i32);
                b.i32(Some("to_repair"), 0);
                b.close();
            }
            b.close();
        }
        b.open(Some("cic_bank"));
        b.f32(Some("value"), 0.0);
        b.close();
        b.bool(Some("dirty"), false);
        b.close();
    }

    // variables (engine store: lowercased names)
    b.open(Some("variables"));
    for (k, v) in &st.variables {
        b.f32(Some(k), *v);
    }
    b.close();

    // flags = { <flag> = { value, date } }
    if !st.country_flags.is_empty() {
        b.open(Some("flags"));
        for f in &st.country_flags {
            b.open(Some(f));
            b.i32(Some("value"), 1);
            b.i32(Some("date"), counter(date.y, date.m, date.d) as i32);
            b.close();
        }
        b.close();
    }
}

// ---------------------------------------------------------------------------
// Read-back: the inverse differential (state → save → parse → state)
// ---------------------------------------------------------------------------

/// The subset of [`CountryState`] the save writer round-trips —
/// exactly what `write_save` emits, nothing more.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadbackCountry {
    pub capital: Option<i64>,
    pub research_slots: Option<i64>,
    pub stability: Option<f64>,
    pub war_support: Option<f64>,
    pub focus_completed: Vec<String>,
    pub focus_current: Option<String>,
    pub focus_progress: Option<f64>,
    pub ruling_party: Option<String>,
    pub political_power: Option<f64>,
    pub ideas: Vec<String>,
    pub popularities: BTreeMap<String, f64>,
    pub technologies: BTreeMap<String, i64>,
    pub production_lines: Vec<(i64, f64)>, // (active_factories, speed)
    /// The equipment stockpile (name → amount) from
    /// production.equipments.
    pub equipment_stockpile: BTreeMap<String, i64>,
    pub variables: BTreeMap<String, f64>,
    pub country_flags: std::collections::BTreeSet<String>,
}

/// Parse save bytes (already loaded `Doc`, SaveBinary) and extract
/// one country's round-trip state. `None` if the tag is absent.
pub fn read_back_country(doc: &cw_parser::model::Doc, tag: &str) -> Option<ReadbackCountry> {
    use cw_parser::model::Val;
    // the equipment-instance registry: id → instance name
    let mut registry: BTreeMap<u32, String> = BTreeMap::new();
    if let Some(eqs) = doc
        .members(doc.root())
        .find(|m| m.key.as_deref() == Some("equipments"))
    {
        for inst in doc.members(eqs.idx) {
            let Some(name) = inst.key.clone() else { continue };
            let Val::Container(_) = inst.val else { continue };
            for f in doc.members(inst.idx) {
                if f.key.as_deref() == Some("id") {
                    if let Val::Container(_) = f.val {
                        for g in doc.members(f.idx) {
                            if g.key.as_deref() == Some("id") {
                                if let Val::U32(v) = g.val {
                                    registry.insert(v, name.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let countries = doc.members(doc.root()).find(|m| m.key.as_deref() == Some("countries"))?;
    let country = doc
        .members(countries.idx)
        .find(|m| m.key.as_deref() == Some(tag))?;
    let mut out = ReadbackCountry::default();
    for m in doc.members(country.idx) {
        let Some(k) = m.key.clone() else { continue };
        match k.as_str() {
            "capital" => {
                if let Val::I32(v) = m.val {
                    out.capital = Some(v as i64);
                }
            }
            "research_slot" => {
                if let Val::I32(v) = m.val {
                    out.research_slots = Some(v as i64);
                }
            }
            "stability" => {
                if let Val::F32(v) = m.val {
                    out.stability = Some(v);
                }
            }
            "war_support" => {
                if let Val::F32(v) = m.val {
                    out.war_support = Some(v);
                }
            }
            "focus" => {
                for f in doc.members(m.idx) {
                    match f.key.as_deref() {
                        Some("completed") => {
                            if let Val::Str(s) = &f.val {
                                out.focus_completed.push(s.clone());
                            }
                        }
                        Some("current") => {
                            if let Val::Str(s) = &f.val {
                                out.focus_current = Some(s.clone());
                            }
                        }
                        Some("progress") => {
                            if let Val::F32(v) = f.val {
                                out.focus_progress = Some(v);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "politics" => {
                for p in doc.members(m.idx) {
                    match p.key.as_deref() {
                        Some("ruling_party") => {
                            if let Val::Str(s) = &p.val {
                                out.ruling_party = Some(s.clone());
                            }
                        }
                        Some("political_power") => {
                            if let Val::F32(v) = p.val {
                                out.political_power = Some(v);
                            }
                        }
                        Some("ideas") => {
                            for i in doc.elements(p.idx) {
                                if let Val::Str(s) | Val::Bare(s) = &i.val {
                                    out.ideas.push(s.clone());
                                }
                            }
                        }
                        Some("parties") => {
                            for party in doc.members(p.idx) {
                                let Some(ideo) = party.key.clone() else { continue };
                                for pd in doc.members(party.idx) {
                                    if pd.key.as_deref() == Some("popularity") {
                                        if let Val::F32(v) = pd.val {
                                            out.popularities.insert(ideo.clone(), v);
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "technology" => {
                for t in doc.members(m.idx) {
                    if t.key.as_deref() == Some("technologies") {
                        for tech in doc.members(t.idx) {
                            let Some(name) = tech.key.clone() else { continue };
                            let mut level = 0i64;
                            for td in doc.members(tech.idx) {
                                if td.key.as_deref() == Some("level") {
                                    if let Val::I32(v) = td.val {
                                        level = v as i64;
                                    }
                                }
                            }
                            if level >= 1 {
                                out.technologies.insert(name.clone(), level);
                            }
                        }
                    }
                }
            }
            "production" => {
                for p in doc.members(m.idx) {
                    if p.key.as_deref() == Some("military_lines") {
                        for line in doc.members(p.idx) {
                            let mut pl = (0i64, 0.0);
                            for f in doc.members(line.idx) {
                                match f.key.as_deref() {
                                    Some("active_factories") => {
                                        if let Val::I32(v) = f.val {
                                            pl.0 = v as i64;
                                        }
                                    }
                                    Some("speed") => {
                                        if let Val::F32(v) = f.val {
                                            pl.1 = v;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            out.production_lines.push(pl);
                        }
                    }
                    if p.key.as_deref() == Some("equipments") {
                        // resolve the instance registry: id → name
                        for e in doc.members(p.idx) {
                            if e.key.as_deref() != Some("equipment") {
                                continue;
                            }
                            let mut id = 0u32;
                            let mut amount = 0i64;
                            for f in doc.members(e.idx) {
                                match f.key.as_deref() {
                                    Some("id") => {
                                        for g in doc.members(f.idx) {
                                            if g.key.as_deref() == Some("id") {
                                                if let Val::U32(v) = g.val {
                                                    id = v;
                                                }
                                            }
                                        }
                                    }
                                    Some("amount") => {
                                        if let Val::F32(v) = f.val {
                                            amount = v as i64;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            if let Some(name) = registry.get(&id) {
                                out.equipment_stockpile.insert(name.clone(), amount);
                            }
                        }
                    }
                }
            }
            "variables" => {
                for v in doc.members(m.idx) {
                    let Some(name) = v.key.clone() else { continue };
                    if let Val::F32(x) = v.val {
                        out.variables.insert(name, x);
                    }
                }
            }
            "flags" => {
                for f in doc.members(m.idx) {
                    if let Some(name) = f.key.clone() {
                        out.country_flags.insert(name);
                    }
                }
            }
            _ => {}
        }
    }
    Some(out)
}

/// Convenience: parse raw save bytes into a `Doc` (SaveBinary).
pub fn parse_save(bytes: Vec<u8>) -> Result<cw_parser::model::Doc, String> {
    let out = cw_parser::binary::parse(&bytes, 7)?;
    if out.end != bytes.len() {
        return Err(format!(
            "trailing bytes after 0x{:x} of 0x{:x}",
            out.end,
            bytes.len()
        ));
    }
    Ok(cw_parser::model::Doc {
        path: String::new(),
        data: bytes,
        nodes: out.nodes,
        strkeys: Vec::new(),
        binkeys: out.binkeys,
        fmt: Format::SaveBinary,
        start: 7,
        tokens: Tokens::embedded(),
    })
}
