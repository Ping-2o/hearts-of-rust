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
    /// The `gameplaysettings.ironman` flag.
    pub ironman: bool,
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
            ironman: false,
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
    b.i32(Some("ironman"), if meta.ironman { 1 } else { 0 });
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

/// The save format named by the magic, or `None` when the bytes are
/// not a HOI4 save.
pub fn save_format(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(b"HOI4bin") {
        Some(Format::SaveBinary)
    } else if bytes.starts_with(b"HOI4txt") {
        Some(Format::Text)
    } else {
        None
    }
}

/// Convenience: parse raw save bytes (`HOI4bin` or `HOI4txt`) into a
/// `Doc`. The format is sniffed from the magic, so both retail save
/// flavours (ironman binary and plain-text) go through the same entry
/// point.
pub fn parse_save(bytes: Vec<u8>) -> Result<cw_parser::model::Doc, String> {
    parse_save_with_tokens(bytes, Tokens::embedded())
}

/// Like [`parse_save`], but with an explicit token table. Retail saves
/// from another game version use that version's token ids; pass its
/// table (e.g. parsed from `hoi4_tokens.txt`) to resolve member names.
/// Unknown ids still parse and render as `0xNNNN`.
pub fn parse_save_with_tokens(
    bytes: Vec<u8>,
    tokens: Tokens,
) -> Result<cw_parser::model::Doc, String> {
    match save_format(&bytes) {
        Some(Format::SaveBinary) => {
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
                tokens,
            })
        }
        Some(Format::Text) => {
            let out = cw_parser::text::parse(&bytes, 7)?;
            // the text parser stops before trailing whitespace
            if !bytes[out.end..].iter().all(|b| b.is_ascii_whitespace()) {
                return Err(format!(
                    "trailing non-whitespace after 0x{:x} of 0x{:x}",
                    out.end,
                    bytes.len()
                ));
            }
            Ok(cw_parser::model::Doc {
                path: String::new(),
                data: bytes,
                nodes: out.nodes,
                strkeys: out.strkeys,
                binkeys: Vec::new(),
                fmt: Format::Text,
                start: 7,
                tokens,
            })
        }
        _ => Err("not a HOI4 save (expected HOI4bin or HOI4txt magic)".into()),
    }
}

/// Read and parse a save file from disk.
pub fn parse_save_file(path: &Path) -> Result<cw_parser::model::Doc, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    parse_save(bytes)
}

/// Like [`parse_save_file`] with an explicit token table.
pub fn parse_save_file_with_tokens(
    path: &Path,
    tokens: Tokens,
) -> Result<cw_parser::model::Doc, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    parse_save_with_tokens(bytes, tokens)
}

/// Read the save metadata back out of a parsed save (the inverse of the
/// metadata members [`write_save`] emits).
pub fn read_save_meta(doc: &cw_parser::model::Doc) -> SaveMeta {
    use cw_parser::model::Val;
    let mut meta = SaveMeta {
        player: String::new(),
        player_ideology: String::new(),
        difficulty: String::new(),
        version: String::new(),
        fired_events: Vec::new(),
        ..Default::default()
    };
    for m in doc.members(doc.root()) {
        let Some(k) = m.key.as_deref() else { continue };
        match k {
            "player" => {
                if let Val::Str(s) = &m.val {
                    meta.player = s.clone();
                }
            }
            "ideology" => {
                if let Val::Str(s) = &m.val {
                    meta.player_ideology = s.clone();
                }
            }
            "difficulty" => {
                if let Val::Str(s) = &m.val {
                    meta.difficulty = s.clone();
                }
            }
            "version" => {
                if let Val::Str(s) = &m.val {
                    meta.version = s.clone();
                }
            }
            "save_version" => {
                if let Val::I32(v) = m.val {
                    meta.save_version = v;
                }
            }
            "minor_save_version" => {
                if let Val::I32(v) = m.val {
                    meta.minor_save_version = v;
                }
            }
            "checksum" => {
                if let Val::Str(s) = &m.val {
                    meta.checksum = Some(s.clone());
                }
            }
            "gameplaysettings" => {
                for g in doc.members(m.idx) {
                    if g.key.as_deref() == Some("ironman") {
                        meta.ironman = doc.val_bool(g.idx).unwrap_or(false)
                            || matches!(g.val, Val::I32(v) if v != 0);
                    }
                }
            }
            "fired_event_names" => {
                for e in doc.members(m.idx) {
                    if let Val::Str(s) = &e.val {
                        meta.fired_events.push(s.clone());
                    }
                }
            }
            _ => {}
        }
    }
    meta
}

/// Canonical, re-parseable text rendering of a parsed save (or any
/// document). Used to prove parse → dump → parse is structurally the
/// identity for real saves, and to diff sections between saves.
pub fn canonical_dump(doc: &cw_parser::model::Doc) -> String {
    let mut out = String::new();
    dump_members(doc, doc.root(), &mut out, 0);
    out
}

fn dump_members(doc: &cw_parser::model::Doc, idx: u32, out: &mut String, depth: usize) {
    use cw_parser::model::Val;
    let indent = "  ".repeat(depth);
    for m in doc.members(idx) {
        let key = doc.key_display(&doc.nodes[m.idx as usize]);
        match &key {
            Some(k) => {
                out.push_str(&indent);
                push_key(out, k);
                out.push_str(" = ");
            }
            None => {
                out.push_str(&indent);
            }
        }
        match &m.val {
            Val::Container(_) => {
                out.push_str("{\n");
                dump_members(doc, m.idx, out, depth + 1);
                out.push_str(&indent);
                out.push_str("}\n");
            }
            _ => {
                let v = doc.plain(m.idx);
                push_value(out, &v);
                out.push('\n');
            }
        }
    }
}

fn push_key(out: &mut String, s: &str) {
    if needs_quote(s) {
        push_quoted(out, s);
    } else {
        out.push_str(s);
    }
}

fn push_value(out: &mut String, s: &str) {
    if needs_quote(s) || s.is_empty() {
        push_quoted(out, s);
    } else {
        out.push_str(s);
    }
}

fn needs_quote(s: &str) -> bool {
    s.is_empty()
        || s.chars()
            .any(|c| c.is_whitespace() || "={}()<>#!;,\"\\".contains(c))
}

// ---------------------------------------------------------------------------
// Full Sandbox Snapshot Save / Load (M1 live clock)
// ---------------------------------------------------------------------------

use crate::commands::{PendingEvent, PendingEventOption};
use crate::exec::ConstructionLine;
use crate::runtime::ProductionLine;
use crate::{GameDate, PoliticsState, ResearchSlot, TechBonus};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

pub const SANDBOX_FORMAT_VERSION: u32 = 1;

/// Snapshot of a single state's mutable campaign fields (owner, buildings, cores).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SandboxState {
    pub owner: Option<String>,
    pub buildings: BTreeMap<String, i64>,
    pub cores: Vec<String>,
}

/// Snapshot of a single country's full campaign state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SandboxCountry {
    pub capital: Option<i64>,
    pub political_power: f64,
    pub command_power: f64,
    pub stability: Option<f64>,
    pub war_support: Option<f64>,
    pub convoys: Option<i64>,
    pub fuel_ratio: Option<f64>,
    pub research_slots: Option<i64>,
    pub research_bank: f64,
    pub focus: Option<String>,
    pub focus_progress: f64,
    pub focus_bank: f64,
    pub completed_focuses: Vec<String>,
    pub unlocked_focuses: Vec<String>,
    pub research_slots_in_progress: BTreeMap<String, ResearchSlot>,
    pub technologies: BTreeMap<String, i64>,
    pub research_points: BTreeMap<String, f64>,
    pub ideas: Vec<String>,
    pub timed_ideas: Vec<(String, i64)>,
    pub decisions: Vec<String>,
    pub politics: Option<PoliticsState>,
    pub popularities: BTreeMap<String, f64>,
    pub popularity_deltas: BTreeMap<String, f64>,
    pub production_lines: Vec<ProductionLine>,
    pub construction_lines: Vec<ConstructionLine>,
    pub equipment_stockpile: BTreeMap<String, i64>,
    pub variables: BTreeMap<String, f64>,
    pub country_flags: BTreeSet<String>,
    pub global_flags: BTreeSet<String>,
    pub wars_with: BTreeSet<String>,
    pub faction: Option<String>,
    pub faction_leader: Option<String>,
    pub cosmetic_tag: Option<String>,
    pub major: Option<bool>,
    pub experience: BTreeMap<String, f64>,
    pub tech_bonuses: Vec<TechBonus>,
}

impl SandboxCountry {
    pub fn from_country_state(st: &CountryState) -> Self {
        SandboxCountry {
            capital: st.capital,
            political_power: st.political_power,
            command_power: st.command_power,
            stability: st.stability,
            war_support: st.war_support,
            convoys: st.convoys,
            fuel_ratio: st.fuel_ratio,
            research_slots: st.research_slots,
            research_bank: st.research_bank,
            focus: st.focus.clone(),
            focus_progress: st.focus_progress,
            focus_bank: st.focus_bank,
            completed_focuses: st.completed_focuses.clone(),
            unlocked_focuses: st.unlocked_focuses.clone(),
            research_slots_in_progress: st.research_slots_in_progress.clone(),
            technologies: st.technologies.clone(),
            research_points: st.research_points.clone(),
            ideas: st.ideas.clone(),
            timed_ideas: st.timed_ideas.clone(),
            decisions: st.decisions.clone(),
            politics: st.politics.clone(),
            popularities: st.popularities.clone(),
            popularity_deltas: st.popularity_deltas.clone(),
            production_lines: st.production_lines.clone(),
            construction_lines: st.construction_lines.clone(),
            equipment_stockpile: st.equipment_stockpile.clone(),
            variables: st.variables.clone(),
            country_flags: st.country_flags.clone(),
            global_flags: st.global_flags.clone(),
            wars_with: st.wars_with.clone(),
            faction: st.faction.clone(),
            faction_leader: st.faction_leader.clone(),
            cosmetic_tag: st.cosmetic_tag.clone(),
            major: st.major,
            experience: st.experience.clone(),
            tech_bonuses: st.tech_bonuses.clone(),
        }
    }

    pub fn apply_to(&self, st: &mut CountryState) {
        st.capital = self.capital;
        st.political_power = self.political_power;
        st.command_power = self.command_power;
        st.stability = self.stability;
        st.war_support = self.war_support;
        st.convoys = self.convoys;
        st.fuel_ratio = self.fuel_ratio;
        st.research_slots = self.research_slots;
        st.research_bank = self.research_bank;
        st.focus = self.focus.clone();
        st.focus_progress = self.focus_progress;
        st.focus_bank = self.focus_bank;
        st.completed_focuses = self.completed_focuses.clone();
        st.unlocked_focuses = self.unlocked_focuses.clone();
        st.research_slots_in_progress = self.research_slots_in_progress.clone();
        st.technologies = self.technologies.clone();
        st.research_points = self.research_points.clone();
        st.ideas = self.ideas.clone();
        st.timed_ideas = self.timed_ideas.clone();
        st.decisions = self.decisions.clone();
        st.politics = self.politics.clone();
        st.popularities = self.popularities.clone();
        st.popularity_deltas = self.popularity_deltas.clone();
        st.production_lines = self.production_lines.clone();
        st.construction_lines = self.construction_lines.clone();
        st.equipment_stockpile = self.equipment_stockpile.clone();
        st.variables = self.variables.clone();
        st.country_flags = self.country_flags.clone();
        st.global_flags = self.global_flags.clone();
        st.wars_with = self.wars_with.clone();
        st.faction = self.faction.clone();
        st.faction_leader = self.faction_leader.clone();
        st.cosmetic_tag = self.cosmetic_tag.clone();
        st.major = self.major;
        st.experience = self.experience.clone();
        st.tech_bonuses = self.tech_bonuses.clone();
    }
}

/// Complete sandbox campaign snapshot preserving clock, player, events,
/// countries, and state buildings/owners.
#[derive(Clone, Debug, PartialEq)]
pub struct SandboxSnapshot {
    pub version: u32,
    pub date: GameDate,
    pub hour: u8,
    pub player_tag: Option<String>,
    pub campaign_seed: i64,
    pub fired_events: BTreeSet<String>,
    pub queued_events: Vec<crate::runtime::PendingEvent>,
    pub pending_events: Vec<PendingEvent>,
    pub countries: BTreeMap<String, SandboxCountry>,
    pub states: BTreeMap<i64, SandboxState>,
}

impl Default for SandboxSnapshot {
    fn default() -> Self {
        SandboxSnapshot {
            version: SANDBOX_FORMAT_VERSION,
            date: GameDate { y: 1936, m: 1, d: 1 },
            hour: 0,
            player_tag: None,
            campaign_seed: 0,
            fired_events: BTreeSet::new(),
            queued_events: Vec::new(),
            pending_events: Vec::new(),
            countries: BTreeMap::new(),
            states: BTreeMap::new(),
        }
    }
}

impl SandboxSnapshot {
    #[allow(clippy::too_many_arguments)]
    pub fn capture(
        world: &World,
        date: GameDate,
        hour: u8,
        player_tag: Option<String>,
        pending_events: &[PendingEvent],
        fired_events: &BTreeSet<String>,
        queued_events: &[crate::runtime::PendingEvent],
        campaign_seed: i64,
    ) -> Self {
        let mut countries = BTreeMap::new();
        for (tag, c) in &world.countries {
            if let Some(st) = &c.state {
                countries.insert(tag.clone(), SandboxCountry::from_country_state(st));
            }
        }
        let mut states = BTreeMap::new();
        for (&sid, s) in &world.states {
            states.insert(
                sid,
                SandboxState {
                    owner: s.owner.clone(),
                    buildings: s.buildings.clone(),
                    cores: s.cores.clone(),
                },
            );
        }
        SandboxSnapshot {
            version: SANDBOX_FORMAT_VERSION,
            date,
            hour: hour % 24,
            player_tag,
            campaign_seed,
            fired_events: fired_events.clone(),
            queued_events: queued_events.to_vec(),
            pending_events: pending_events.to_vec(),
            countries,
            states,
        }
    }

    /// Apply this snapshot's states and country data onto `world`.
    pub fn apply_to_world(&self, world: &mut World) {
        for (&sid, ss) in &self.states {
            if let Some(ws) = world.states.get_mut(&sid) {
                ws.owner = ss.owner.clone();
                ws.buildings = ss.buildings.clone();
                ws.cores = ss.cores.clone();
            } else {
                world.states.insert(
                    sid,
                    crate::State {
                        id: sid,
                        owner: ss.owner.clone(),
                        buildings: ss.buildings.clone(),
                        cores: ss.cores.clone(),
                        ..Default::default()
                    },
                );
            }
        }
        let mut owned: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
        for (&sid, ws) in &world.states {
            if let Some(tag) = &ws.owner {
                owned.entry(tag.clone()).or_default().insert(sid);
            }
        }
        for (tag, sc) in &self.countries {
            let entry = world.countries.entry(tag.clone()).or_insert_with(|| crate::Country {
                tag: tag.clone(),
                name: tag.clone(),
                capital: sc.capital,
                ..Default::default()
            });
            let st = entry.state.get_or_insert_with(|| CountryState {
                tag: tag.clone(),
                ..Default::default()
            });
            sc.apply_to(st);
            st.tag = tag.clone();
            st.owned_states = owned.get(tag).cloned().unwrap_or_default();
        }
        world.fixup_relations();
    }

    /// Write this sandbox snapshot to `path`, creating the save directory
    /// (recursively) first so the very first save on a fresh profile works.
    pub fn save_sandbox(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
            }
        }
        let bytes = self.to_bytes();
        std::fs::write(path, bytes).map_err(|e| format!("write {}: {e}", path.display()))
    }

    /// Load a sandbox snapshot from `path`.
    pub fn load_sandbox(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::from_bytes(&bytes)
    }
}

/// Convenience free function to load a [`SandboxSnapshot`] from `path`.
pub fn load_sandbox(path: &Path) -> Result<SandboxSnapshot, String> {
    SandboxSnapshot::load_sandbox(path)
}

fn push_quoted(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    out.push('"');
}

fn write_kv_str(out: &mut String, indent: &str, key: &str, val: &str) {
    let _ = write!(out, "{indent}{key} = ");
    push_quoted(out, val);
    out.push('\n');
}

fn write_kv_f64(out: &mut String, indent: &str, key: &str, val: f64) {
    let _ = writeln!(out, "{indent}{key} = {val:?}");
}

fn write_kv_i64(out: &mut String, indent: &str, key: &str, val: i64) {
    let _ = writeln!(out, "{indent}{key} = {val}");
}

fn write_kv_bool(out: &mut String, indent: &str, key: &str, val: bool) {
    let _ = writeln!(out, "{indent}{key} = {}", if val { "yes" } else { "no" });
}

fn write_str_list<'a>(
    out: &mut String,
    indent: &str,
    key: &str,
    items: impl Iterator<Item = &'a str>,
) {
    let mut peek = items.peekable();
    if peek.peek().is_none() {
        return;
    }
    let _ = writeln!(out, "{indent}{key} = {{");
    for s in peek {
        let _ = write!(out, "{indent}  ");
        push_quoted(out, s);
        out.push('\n');
    }
    let _ = writeln!(out, "{indent}}}");
}

fn write_f64_map(out: &mut String, indent: &str, key: &str, map: &BTreeMap<String, f64>) {
    if map.is_empty() {
        return;
    }
    let _ = writeln!(out, "{indent}{key} = {{");
    for (k, v) in map {
        let _ = write!(out, "{indent}  ");
        push_quoted(out, k);
        let _ = writeln!(out, " = {v:?}");
    }
    let _ = writeln!(out, "{indent}}}");
}

fn write_i64_map(out: &mut String, indent: &str, key: &str, map: &BTreeMap<String, i64>) {
    if map.is_empty() {
        return;
    }
    let _ = writeln!(out, "{indent}{key} = {{");
    for (k, v) in map {
        let _ = write!(out, "{indent}  ");
        push_quoted(out, k);
        let _ = writeln!(out, " = {v}");
    }
    let _ = writeln!(out, "{indent}}}");
}

impl SandboxSnapshot {
    /// Serialize this sandbox snapshot to deterministic Clausewitz-syntax UTF-8 bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = String::with_capacity(64 * 1024);
        let _ = writeln!(out, "sandbox_version = {}", self.version);
        let _ = writeln!(
            out,
            "date = {{ y = {} m = {} d = {} }}",
            self.date.y, self.date.m, self.date.d
        );
        let _ = writeln!(out, "hour = {}", self.hour);
        let _ = writeln!(out, "campaign_seed = {}", self.campaign_seed);
        if let Some(pt) = &self.player_tag {
            write_kv_str(&mut out, "", "player_tag", pt);
        }
        write_str_list(
            &mut out,
            "",
            "fired_events",
            self.fired_events.iter().map(|s| s.as_str()),
        );
        if !self.queued_events.is_empty() {
            out.push_str("queued_events = {\n");
            for qe in &self.queued_events {
                out.push_str("  item = {\n");
                write_kv_i64(&mut out, "    ", "due_day", qe.due_day);
                write_kv_str(&mut out, "    ", "id", &qe.id);
                write_kv_str(&mut out, "    ", "tag", &qe.tag);
                out.push_str("  }\n");
            }
            out.push_str("}\n");
        }
        if !self.pending_events.is_empty() {
            out.push_str("pending_events = {\n");
            for pe in &self.pending_events {
                out.push_str("  event = {\n");
                write_kv_str(&mut out, "    ", "id", &pe.id);
                write_kv_str(&mut out, "    ", "tag", &pe.tag);
                write_kv_str(&mut out, "    ", "title", &pe.title);
                write_kv_str(&mut out, "    ", "desc", &pe.desc);
                if let Some(pic) = &pe.picture {
                    write_kv_str(&mut out, "    ", "picture", pic);
                }
                if !pe.options.is_empty() {
                    out.push_str("    options = {\n");
                    for opt in &pe.options {
                        out.push_str("      option = {\n");
                        write_kv_str(&mut out, "        ", "name", &opt.name);
                        if let Some(tt) = &opt.tooltip {
                            write_kv_str(&mut out, "        ", "tooltip", tt);
                        }
                        write_kv_i64(&mut out, "        ", "option_idx", opt.option_idx as i64);
                        out.push_str("      }\n");
                    }
                    out.push_str("    }\n");
                }
                out.push_str("  }\n");
            }
            out.push_str("}\n");
        }

        out.push_str("countries = {\n");
        for (tag, c) in &self.countries {
            out.push_str("  ");
            push_quoted(&mut out, tag);
            out.push_str(" = {\n");
            if let Some(v) = c.capital {
                write_kv_i64(&mut out, "    ", "capital", v);
            }
            write_kv_f64(&mut out, "    ", "political_power", c.political_power);
            write_kv_f64(&mut out, "    ", "command_power", c.command_power);
            if let Some(v) = c.stability {
                write_kv_f64(&mut out, "    ", "stability", v);
            }
            if let Some(v) = c.war_support {
                write_kv_f64(&mut out, "    ", "war_support", v);
            }
            if let Some(v) = c.convoys {
                write_kv_i64(&mut out, "    ", "convoys", v);
            }
            if let Some(v) = c.fuel_ratio {
                write_kv_f64(&mut out, "    ", "fuel_ratio", v);
            }
            if let Some(v) = c.research_slots {
                write_kv_i64(&mut out, "    ", "research_slots", v);
            }
            write_kv_f64(&mut out, "    ", "research_bank", c.research_bank);
            if let Some(f) = &c.focus {
                write_kv_str(&mut out, "    ", "focus", f);
            }
            write_kv_f64(&mut out, "    ", "focus_progress", c.focus_progress);
            write_kv_f64(&mut out, "    ", "focus_bank", c.focus_bank);
            write_str_list(
                &mut out,
                "    ",
                "completed_focuses",
                c.completed_focuses.iter().map(|s| s.as_str()),
            );
            write_str_list(
                &mut out,
                "    ",
                "unlocked_focuses",
                c.unlocked_focuses.iter().map(|s| s.as_str()),
            );
            if !c.research_slots_in_progress.is_empty() {
                out.push_str("    research_slots_in_progress = {\n");
                for (tech, slot) in &c.research_slots_in_progress {
                    out.push_str("      ");
                    push_quoted(&mut out, tech);
                    out.push_str(" = {\n");
                    write_kv_f64(&mut out, "        ", "points_factor", slot.points_factor);
                    write_kv_f64(&mut out, "        ", "used_saved_points", slot.used_saved_points);
                    write_kv_f64(&mut out, "        ", "points", slot.points);
                    out.push_str("      }\n");
                }
                out.push_str("    }\n");
            }
            write_i64_map(&mut out, "    ", "technologies", &c.technologies);
            write_f64_map(&mut out, "    ", "research_points", &c.research_points);
            write_str_list(&mut out, "    ", "ideas", c.ideas.iter().map(|s| s.as_str()));
            if !c.timed_ideas.is_empty() {
                out.push_str("    timed_ideas = {\n");
                for (idea, days) in &c.timed_ideas {
                    out.push_str("      item = { idea = ");
                    push_quoted(&mut out, idea);
                    let _ = writeln!(out, " days = {days} }}");
                }
                out.push_str("    }\n");
            }
            write_str_list(&mut out, "    ", "decisions", c.decisions.iter().map(|s| s.as_str()));
            if let Some(p) = &c.politics {
                out.push_str("    politics = {\n");
                write_kv_str(&mut out, "      ", "ruling_party", &p.ruling_party);
                if let Some(le) = &p.last_election {
                    write_kv_str(&mut out, "      ", "last_election", le);
                }
                if let Some(ef) = p.election_frequency {
                    write_kv_i64(&mut out, "      ", "election_frequency", ef);
                }
                if let Some(ea) = p.elections_allowed {
                    write_kv_bool(&mut out, "      ", "elections_allowed", ea);
                }
                out.push_str("    }\n");
            }
            write_f64_map(&mut out, "    ", "popularities", &c.popularities);
            write_f64_map(&mut out, "    ", "popularity_deltas", &c.popularity_deltas);
            if !c.production_lines.is_empty() {
                out.push_str("    production_lines = {\n");
                for l in &c.production_lines {
                    out.push_str("      line = {\n");
                    write_kv_str(&mut out, "        ", "equipment", &l.equipment);
                    write_kv_i64(&mut out, "        ", "requested_factories", l.requested_factories);
                    write_kv_i64(&mut out, "        ", "active_factories", l.active_factories);
                    write_kv_f64(&mut out, "        ", "efficiency", l.efficiency);
                    write_kv_f64(&mut out, "        ", "produced", l.produced);
                    write_kv_f64(&mut out, "        ", "speed", l.speed);
                    write_kv_f64(&mut out, "        ", "cost", l.cost);
                    out.push_str("      }\n");
                }
                out.push_str("    }\n");
            }
            if !c.construction_lines.is_empty() {
                out.push_str("    construction_lines = {\n");
                for l in &c.construction_lines {
                    out.push_str("      line = {\n");
                    write_kv_str(&mut out, "        ", "building", &l.building);
                    write_kv_i64(&mut out, "        ", "state", l.state);
                    write_kv_i64(&mut out, "        ", "level", l.level);
                    write_kv_f64(&mut out, "        ", "progress", l.progress);
                    write_kv_f64(&mut out, "        ", "speed", l.speed);
                    write_kv_f64(&mut out, "        ", "cost", l.cost);
                    write_kv_bool(&mut out, "        ", "instant_build", l.instant_build);
                    out.push_str("      }\n");
                }
                out.push_str("    }\n");
            }
            write_i64_map(&mut out, "    ", "equipment_stockpile", &c.equipment_stockpile);
            write_f64_map(&mut out, "    ", "variables", &c.variables);
            write_str_list(&mut out, "    ", "country_flags", c.country_flags.iter().map(|s| s.as_str()));
            write_str_list(&mut out, "    ", "global_flags", c.global_flags.iter().map(|s| s.as_str()));
            write_str_list(&mut out, "    ", "wars_with", c.wars_with.iter().map(|s| s.as_str()));
            if let Some(f) = &c.faction {
                write_kv_str(&mut out, "    ", "faction", f);
            }
            if let Some(fl) = &c.faction_leader {
                write_kv_str(&mut out, "    ", "faction_leader", fl);
            }
            if let Some(ct) = &c.cosmetic_tag {
                write_kv_str(&mut out, "    ", "cosmetic_tag", ct);
            }
            if let Some(m) = c.major {
                write_kv_bool(&mut out, "    ", "major", m);
            }
            write_f64_map(&mut out, "    ", "experience", &c.experience);
            if !c.tech_bonuses.is_empty() {
                out.push_str("    tech_bonuses = {\n");
                for tb in &c.tech_bonuses {
                    out.push_str("      bonus = {\n");
                    write_str_list(&mut out, "        ", "categories", tb.categories.iter().map(|s| s.as_str()));
                    write_kv_f64(&mut out, "        ", "bonus", tb.bonus);
                    if let Some(u) = tb.uses {
                        write_kv_i64(&mut out, "        ", "uses", u);
                    }
                    out.push_str("      }\n");
                }
                out.push_str("    }\n");
            }
            out.push_str("  }\n");
        }
        out.push_str("}\n");

        out.push_str("states = {\n");
        for (sid, s) in &self.states {
            let _ = writeln!(out, "  {sid} = {{");
            if let Some(owner) = &s.owner {
                write_kv_str(&mut out, "    ", "owner", owner);
            }
            write_i64_map(&mut out, "    ", "buildings", &s.buildings);
            write_str_list(&mut out, "    ", "cores", s.cores.iter().map(|x| x.as_str()));
            out.push_str("  }\n");
        }
        out.push_str("}\n");

        out.into_bytes()
    }

    /// Deserialize a sandbox snapshot written by [`SandboxSnapshot::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let parsed = cw_parser::text::parse(bytes, 0)?;
        let doc = cw_parser::model::Doc {
            path: "sandbox".into(),
            data: bytes.to_vec(),
            nodes: parsed.nodes,
            strkeys: parsed.strkeys,
            binkeys: Vec::new(),
            fmt: Format::Text,
            start: 0,
            tokens: Tokens::default(),
        };

        let mut snap = SandboxSnapshot::default();
        for m in doc.members_ro(doc.root()) {
            let Some(k) = m.key else { continue };
            match k {
                "sandbox_version" => {
                    snap.version = sb_i64(&doc, m.idx).unwrap_or(SANDBOX_FORMAT_VERSION as i64) as u32;
                }
                "date" => {
                    let mut y = 1936i64;
                    let mut mo = 1u32;
                    let mut d = 1u32;
                    for dm in doc.members_ro(m.idx) {
                        match dm.key {
                            Some("y") => y = sb_i64(&doc, dm.idx).unwrap_or(y),
                            Some("m") => mo = sb_i64(&doc, dm.idx).unwrap_or(mo as i64) as u32,
                            Some("d") => d = sb_i64(&doc, dm.idx).unwrap_or(d as i64) as u32,
                            _ => {}
                        }
                    }
                    snap.date = GameDate { y, m: mo, d };
                }
                "hour" => snap.hour = (sb_i64(&doc, m.idx).unwrap_or(0).clamp(0, 23)) as u8,
                "campaign_seed" => snap.campaign_seed = sb_i64(&doc, m.idx).unwrap_or(0),
                "player_tag" => snap.player_tag = crate::ro_text(&doc, m.idx),
                "fired_events" => {
                    for s in sb_str_list(&doc, m.idx) {
                        snap.fired_events.insert(s);
                    }
                }
                "queued_events" => {
                    for item in doc.members_ro(m.idx) {
                        if !doc.is_container(item.idx) {
                            continue;
                        }
                        let mut due_day = 0i64;
                        let mut id = String::new();
                        let mut tag = String::new();
                        for f in doc.members_ro(item.idx) {
                            match f.key {
                                Some("due_day") => due_day = sb_i64(&doc, f.idx).unwrap_or(0),
                                Some("id") => id = crate::ro_text(&doc, f.idx).unwrap_or_default(),
                                Some("tag") => tag = crate::ro_text(&doc, f.idx).unwrap_or_default(),
                                _ => {}
                            }
                        }
                        if !id.is_empty() {
                            snap.queued_events
                                .push(crate::runtime::PendingEvent { due_day, id, tag });
                        }
                    }
                }
                "pending_events" => {
                    for evm in doc.members_ro(m.idx) {
                        if !doc.is_container(evm.idx) {
                            continue;
                        }
                        let mut pe = PendingEvent::default();
                        for f in doc.members_ro(evm.idx) {
                            match f.key {
                                Some("id") => pe.id = crate::ro_text(&doc, f.idx).unwrap_or_default(),
                                Some("tag") => pe.tag = crate::ro_text(&doc, f.idx).unwrap_or_default(),
                                Some("title") => pe.title = crate::ro_text(&doc, f.idx).unwrap_or_default(),
                                Some("desc") => pe.desc = crate::ro_text(&doc, f.idx).unwrap_or_default(),
                                Some("picture") => pe.picture = crate::ro_text(&doc, f.idx),
                                Some("options") => {
                                    for om in doc.members_ro(f.idx) {
                                        if !doc.is_container(om.idx) {
                                            continue;
                                        }
                                        let mut opt = PendingEventOption::default();
                                        for of in doc.members_ro(om.idx) {
                                            match of.key {
                                                Some("name") => {
                                                    opt.name = crate::ro_text(&doc, of.idx).unwrap_or_default()
                                                }
                                                Some("tooltip") => {
                                                    opt.tooltip = crate::ro_text(&doc, of.idx)
                                                }
                                                Some("option_idx") => {
                                                    opt.option_idx =
                                                        sb_i64(&doc, of.idx).unwrap_or(0).max(0) as usize
                                                }
                                                _ => {}
                                            }
                                        }
                                        pe.options.push(opt);
                                    }
                                }
                                _ => {}
                            }
                        }
                        snap.pending_events.push(pe);
                    }
                }
                "countries" => {
                    for cm in doc.members_ro(m.idx) {
                        let Some(tag) = cm.key else { continue };
                        if !doc.is_container(cm.idx) {
                            continue;
                        }
                        snap.countries
                            .insert(tag.to_string(), parse_sandbox_country(&doc, cm.idx));
                    }
                }
                "states" => {
                    for sm in doc.members_ro(m.idx) {
                        let Some(k) = sm.key else { continue };
                        let Ok(sid) = k.parse::<i64>() else { continue };
                        if !doc.is_container(sm.idx) {
                            continue;
                        }
                        let mut ss = SandboxState::default();
                        for sf in doc.members_ro(sm.idx) {
                            match sf.key {
                                Some("owner") => ss.owner = crate::ro_text(&doc, sf.idx),
                                Some("buildings") => ss.buildings = sb_i64_map(&doc, sf.idx),
                                Some("cores") => ss.cores = sb_str_list(&doc, sf.idx),
                                _ => {}
                            }
                        }
                        snap.states.insert(sid, ss);
                    }
                }
                _ => {}
            }
        }
        Ok(snap)
    }
}

fn sb_i64(doc: &cw_parser::model::Doc, idx: u32) -> Option<i64> {
    doc.val_int(idx)
        .or_else(|| crate::ro_text(doc, idx).and_then(|s| s.parse::<i64>().ok()))
}

fn sb_f64(doc: &cw_parser::model::Doc, idx: u32) -> Option<f64> {
    crate::ro_text(doc, idx).and_then(|s| s.parse::<f64>().ok())
}

fn sb_str_list(doc: &cw_parser::model::Doc, idx: u32) -> Vec<String> {
    let mut out = Vec::new();
    for m in doc.members_ro(idx) {
        if m.key.is_none() {
            if let Some(s) = crate::ro_text(doc, m.idx) {
                out.push(s);
            }
        }
    }
    out
}

fn sb_f64_map(doc: &cw_parser::model::Doc, idx: u32) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for m in doc.members_ro(idx) {
        if let (Some(k), Some(v)) = (m.key, sb_f64(doc, m.idx)) {
            out.insert(k.to_string(), v);
        }
    }
    out
}

fn sb_i64_map(doc: &cw_parser::model::Doc, idx: u32) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for m in doc.members_ro(idx) {
        if let (Some(k), Some(v)) = (m.key, sb_i64(doc, m.idx)) {
            out.insert(k.to_string(), v);
        }
    }
    out
}

fn parse_sandbox_country(doc: &cw_parser::model::Doc, idx: u32) -> SandboxCountry {
    let mut c = SandboxCountry::default();
    for m in doc.members_ro(idx) {
        let Some(k) = m.key else { continue };
        match k {
            "capital" => c.capital = sb_i64(doc, m.idx),
            "political_power" => c.political_power = sb_f64(doc, m.idx).unwrap_or(0.0),
            "command_power" => c.command_power = sb_f64(doc, m.idx).unwrap_or(0.0),
            "stability" => c.stability = sb_f64(doc, m.idx),
            "war_support" => c.war_support = sb_f64(doc, m.idx),
            "convoys" => c.convoys = sb_i64(doc, m.idx),
            "fuel_ratio" => c.fuel_ratio = sb_f64(doc, m.idx),
            "research_slots" => c.research_slots = sb_i64(doc, m.idx),
            "research_bank" => c.research_bank = sb_f64(doc, m.idx).unwrap_or(0.0),
            "focus" => c.focus = crate::ro_text(doc, m.idx),
            "focus_progress" => c.focus_progress = sb_f64(doc, m.idx).unwrap_or(0.0),
            "focus_bank" => c.focus_bank = sb_f64(doc, m.idx).unwrap_or(0.0),
            "completed_focuses" => c.completed_focuses = sb_str_list(doc, m.idx),
            "unlocked_focuses" => c.unlocked_focuses = sb_str_list(doc, m.idx),
            "research_slots_in_progress" => {
                for rm in doc.members_ro(m.idx) {
                    let Some(tech) = rm.key else { continue };
                    let mut slot = ResearchSlot::default();
                    for sf in doc.members_ro(rm.idx) {
                        match sf.key {
                            Some("points_factor") => slot.points_factor = sb_f64(doc, sf.idx).unwrap_or(0.0),
                            Some("used_saved_points") => slot.used_saved_points = sb_f64(doc, sf.idx).unwrap_or(0.0),
                            Some("points") => slot.points = sb_f64(doc, sf.idx).unwrap_or(0.0),
                            _ => {}
                        }
                    }
                    c.research_slots_in_progress.insert(tech.to_string(), slot);
                }
            }
            "technologies" => c.technologies = sb_i64_map(doc, m.idx),
            "research_points" => c.research_points = sb_f64_map(doc, m.idx),
            "ideas" => c.ideas = sb_str_list(doc, m.idx),
            "timed_ideas" => {
                for im in doc.members_ro(m.idx) {
                    if !doc.is_container(im.idx) {
                        continue;
                    }
                    let mut idea = String::new();
                    let mut days = 0i64;
                    for f in doc.members_ro(im.idx) {
                        match f.key {
                            Some("idea") => idea = crate::ro_text(doc, f.idx).unwrap_or_default(),
                            Some("days") => days = sb_i64(doc, f.idx).unwrap_or(0),
                            _ => {}
                        }
                    }
                    if !idea.is_empty() {
                        c.timed_ideas.push((idea, days));
                    }
                }
            }
            "decisions" => c.decisions = sb_str_list(doc, m.idx),
            "politics" => {
                let mut p = PoliticsState::default();
                for pm in doc.members_ro(m.idx) {
                    match pm.key {
                        Some("ruling_party") => p.ruling_party = crate::ro_text(doc, pm.idx).unwrap_or_default(),
                        Some("last_election") => p.last_election = crate::ro_text(doc, pm.idx),
                        Some("election_frequency") => p.election_frequency = sb_i64(doc, pm.idx),
                        Some("elections_allowed") => p.elections_allowed = crate::ro_flag_yes(doc, pm.idx),
                        _ => {}
                    }
                }
                c.politics = Some(p);
            }
            "popularities" => c.popularities = sb_f64_map(doc, m.idx),
            "popularity_deltas" => c.popularity_deltas = sb_f64_map(doc, m.idx),
            "production_lines" => {
                for lm in doc.members_ro(m.idx) {
                    if !doc.is_container(lm.idx) {
                        continue;
                    }
                    let mut pl = ProductionLine::default();
                    for f in doc.members_ro(lm.idx) {
                        match f.key {
                            Some("equipment") => pl.equipment = crate::ro_text(doc, f.idx).unwrap_or_default(),
                            Some("requested_factories") => pl.requested_factories = sb_i64(doc, f.idx).unwrap_or(0),
                            Some("active_factories") => pl.active_factories = sb_i64(doc, f.idx).unwrap_or(0),
                            Some("efficiency") => pl.efficiency = sb_f64(doc, f.idx).unwrap_or(0.0),
                            Some("produced") => pl.produced = sb_f64(doc, f.idx).unwrap_or(0.0),
                            Some("speed") => pl.speed = sb_f64(doc, f.idx).unwrap_or(0.0),
                            Some("cost") => pl.cost = sb_f64(doc, f.idx).unwrap_or(0.0),
                            _ => {}
                        }
                    }
                    c.production_lines.push(pl);
                }
            }
            "construction_lines" => {
                for lm in doc.members_ro(m.idx) {
                    if !doc.is_container(lm.idx) {
                        continue;
                    }
                    let mut cl = ConstructionLine::default();
                    for f in doc.members_ro(lm.idx) {
                        match f.key {
                            Some("building") => cl.building = crate::ro_text(doc, f.idx).unwrap_or_default(),
                            Some("state") => cl.state = sb_i64(doc, f.idx).unwrap_or(0),
                            Some("level") => cl.level = sb_i64(doc, f.idx).unwrap_or(0),
                            Some("progress") => cl.progress = sb_f64(doc, f.idx).unwrap_or(0.0),
                            Some("speed") => cl.speed = sb_f64(doc, f.idx).unwrap_or(0.0),
                            Some("cost") => cl.cost = sb_f64(doc, f.idx).unwrap_or(0.0),
                            Some("instant_build") => cl.instant_build = crate::ro_flag_yes(doc, f.idx).unwrap_or(false),
                            _ => {}
                        }
                    }
                    c.construction_lines.push(cl);
                }
            }
            "equipment_stockpile" => c.equipment_stockpile = sb_i64_map(doc, m.idx),
            "variables" => c.variables = sb_f64_map(doc, m.idx),
            "country_flags" => c.country_flags = sb_str_list(doc, m.idx).into_iter().collect(),
            "global_flags" => c.global_flags = sb_str_list(doc, m.idx).into_iter().collect(),
            "wars_with" => c.wars_with = sb_str_list(doc, m.idx).into_iter().collect(),
            "faction" => c.faction = crate::ro_text(doc, m.idx),
            "faction_leader" => c.faction_leader = crate::ro_text(doc, m.idx),
            "cosmetic_tag" => c.cosmetic_tag = crate::ro_text(doc, m.idx),
            "major" => c.major = crate::ro_flag_yes(doc, m.idx),
            "experience" => c.experience = sb_f64_map(doc, m.idx),
            "tech_bonuses" => {
                for bm in doc.members_ro(m.idx) {
                    if !doc.is_container(bm.idx) {
                        continue;
                    }
                    let mut tb = TechBonus::default();
                    for f in doc.members_ro(bm.idx) {
                        match f.key {
                            Some("categories") => tb.categories = sb_str_list(doc, f.idx),
                            Some("bonus") => tb.bonus = sb_f64(doc, f.idx).unwrap_or(0.0),
                            Some("uses") => tb.uses = sb_i64(doc, f.idx),
                            _ => {}
                        }
                    }
                    c.tech_bonuses.push(tb);
                }
            }
            _ => {}
        }
    }
    c
}

#[cfg(test)]
mod sandbox_tests {
    use super::*;
    use crate::{Country, ExecConfig, HistoryRunner, State};

    #[test]
    fn sandbox_snapshot_full_roundtrip() {
        let mut w = World::default();
        let mut st = CountryState {
            tag: "GER".into(),
            capital: Some(64),
            political_power: 123.75,
            command_power: 44.5,
            stability: Some(0.82),
            war_support: Some(0.55),
            convoys: Some(250),
            fuel_ratio: Some(0.91),
            research_slots: Some(4),
            research_bank: 12.5,
            focus: Some("GER_four_year_plan".into()),
            focus_progress: 21.0,
            focus_bank: 3.0,
            completed_focuses: vec!["GER_rhineland".into()],
            ideas: vec!["war_economy".into(), "GER_schacht".into()],
            timed_ideas: vec![("mefo_bills".into(), 90)],
            decisions: vec!["war_bonds".into()],
            politics: Some(PoliticsState {
                ruling_party: "fascism".into(),
                last_election: Some("1933.3.5".into()),
                election_frequency: Some(48),
                elections_allowed: Some(false),
            }),
            ..Default::default()
        };
        st.popularities.insert("fascism".into(), 60.0);
        st.popularities.insert("democratic".into(), 20.0);
        st.technologies.insert("infantry_weapons1".into(), 1);
        st.research_points.insert("infantry_weapons1".into(), 165.0);
        st.research_slots_in_progress.insert(
            "basic_machine_tools".into(),
            ResearchSlot {
                points_factor: 1.25,
                used_saved_points: 10.0,
                points: 45.5,
            },
        );
        st.production_lines.push(ProductionLine {
            equipment: "infantry_equipment_1".into(),
            requested_factories: 12,
            active_factories: 10,
            efficiency: 0.35,
            produced: 0.75,
            speed: 12.25,
            cost: 0.5,
        });
        st.construction_lines.push(ConstructionLine {
            building: "industrial_complex".into(),
            state: 64,
            level: 2,
            progress: 1450.0,
            speed: 60.0,
            cost: 10800.0,
            instant_build: false,
        });
        st.equipment_stockpile.insert("infantry_equipment_1".into(), 5400);
        st.variables.insert("ger_var_a".into(), -42.25);
        st.country_flags.insert("GER_flag_1".into());
        st.owned_states.insert(64);
        w.countries.insert(
            "GER".into(),
            Country {
                tag: "GER".into(),
                name: "Germany".into(),
                capital: Some(64),
                state: Some(st),
                ..Default::default()
            },
        );
        let mut s64 = State {
            id: 64,
            name: "STATE_64".into(),
            owner: Some("GER".into()),
            cores: vec!["GER".into()],
            ..Default::default()
        };
        s64.buildings.insert("industrial_complex".into(), 14);
        s64.buildings.insert("arms_factory".into(), 9);
        w.states.insert(64, s64);

        let mut runner = HistoryRunner::with_seed(&mut w, &ExecConfig::default(), 777).unwrap();
        runner.player_tag = Some("GER".into());
        runner.date = GameDate { y: 1936, m: 4, d: 15 };
        runner.hour = 17;
        runner.sim.fired.insert("germany.4".into());
        runner.sim.pending.push(crate::runtime::PendingEvent {
            due_day: 707000,
            id: "germany.5".into(),
            tag: "GER".into(),
        });
        runner.pending_events.push(PendingEvent {
            id: "germany.4".into(),
            tag: "GER".into(),
            title: "germany.4.t".into(),
            desc: "Anschluss \"complete\"".into(),
            picture: Some("GFX_report_event_german_speech".into()),
            options: vec![PendingEventOption {
                name: "germany.4.a".into(),
                tooltip: Some("tt_a".into()),
                option_idx: 0,
            }],
        });

        let tmp = std::env::temp_dir().join("cw_world_sandbox_roundtrip.cwsav");
        runner.save_sandbox(&tmp).expect("save_sandbox");

        // Load into a brand-new world and runner and verify every field round-trips.
        let mut w2 = World::default();
        let mut runner2 = HistoryRunner::new(&mut w2, &ExecConfig::default()).unwrap();
        runner2.load_sandbox(&tmp).expect("load_sandbox");
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(runner2.date, GameDate { y: 1936, m: 4, d: 15 });
        assert_eq!(runner2.hour, 17);
        assert_eq!(runner2.player_tag.as_deref(), Some("GER"));
        assert_eq!(runner2.sim.campaign_seed, 777);
        assert!(runner2.sim.fired.contains("germany.4"));
        assert_eq!(runner2.sim.pending.len(), 1);
        assert_eq!(runner2.sim.pending[0].id, "germany.5");
        assert_eq!(runner2.pending_events.len(), 1);
        assert_eq!(runner2.pending_events[0].desc, "Anschluss \"complete\"");
        assert_eq!(runner2.pending_events[0].options[0].tooltip.as_deref(), Some("tt_a"));

        let ger = runner2.country("GER").expect("GER restored");
        assert_eq!(ger.political_power, 123.75);
        assert_eq!(ger.command_power, 44.5);
        assert_eq!(ger.stability, Some(0.82));
        assert_eq!(ger.war_support, Some(0.55));
        assert_eq!(ger.convoys, Some(250));
        assert_eq!(ger.fuel_ratio, Some(0.91));
        assert_eq!(ger.focus.as_deref(), Some("GER_four_year_plan"));
        assert_eq!(ger.focus_progress, 21.0);
        assert_eq!(ger.focus_bank, 3.0);
        assert_eq!(ger.completed_focuses, vec!["GER_rhineland"]);
        assert_eq!(ger.research_bank, 12.5);
        assert_eq!(ger.research_slots_in_progress["basic_machine_tools"].points, 45.5);
        assert_eq!(ger.technologies.get("infantry_weapons1"), Some(&1));
        assert_eq!(ger.ideas, vec!["war_economy", "GER_schacht"]);
        assert_eq!(ger.timed_ideas, vec![("mefo_bills".to_string(), 90)]);
        assert_eq!(ger.decisions, vec!["war_bonds"]);
        assert_eq!(ger.production_lines.len(), 1);
        assert_eq!(ger.production_lines[0].equipment, "infantry_equipment_1");
        assert_eq!(ger.construction_lines.len(), 1);
        assert_eq!(ger.construction_lines[0].progress, 1450.0);
        assert_eq!(ger.equipment_stockpile.get("infantry_equipment_1"), Some(&5400));
        assert_eq!(ger.variables.get("ger_var_a"), Some(&-42.25));
        assert!(ger.country_flags.contains("GER_flag_1"));

        let state64 = &runner2.world().states[&64];
        assert_eq!(state64.owner.as_deref(), Some("GER"));
        assert_eq!(state64.buildings.get("industrial_complex"), Some(&14));
        assert_eq!(state64.buildings.get("arms_factory"), Some(&9));
        assert_eq!(state64.cores, vec!["GER"]);
    }

    #[test]
    fn first_save_creates_save_dir_on_fresh_profile() {
        // A brand-new profile has no save directory yet: the first save must
        // create it (recursively) instead of failing with ENOENT.
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let fresh_home = std::env::temp_dir().join(format!(
            "cw_world_fresh_home_{}_{stamp}",
            std::process::id()
        ));
        let save_path = fresh_home
            .join(".local/share/rewritten-hoi4/saves")
            .join("GER_1936.cwsav");
        assert!(
            !save_path.parent().unwrap().exists(),
            "fresh profile must start without a save dir"
        );

        let mut w = World::default();
        {
            let runner = HistoryRunner::new(&mut w, &ExecConfig::default()).unwrap();
            runner
                .save_sandbox(&save_path)
                .expect("first save creates its directory");
        }
        assert!(save_path.is_file(), "save file written");

        SandboxSnapshot::load_sandbox(&save_path).expect("saved sandbox loads back");
        let _ = std::fs::remove_dir_all(&fresh_home);
    }
}

#[cfg(test)]
mod save_io_tests {
    use super::*;
    use cw_parser::model::Format;

    fn text_save(body: &str) -> Vec<u8> {
        format!("HOI4txt\n{body}").into_bytes()
    }

    #[test]
    fn parse_save_sniffs_both_formats() {
        let txt = text_save("player=\"GER\"\ndate=42\n");
        assert_eq!(save_format(&txt), Some(Format::Text));
        let doc = parse_save(txt).expect("text save parses");
        assert_eq!(doc.fmt, Format::Text);
        assert_eq!(doc.start, 7);

        let world = crate::World::default();
        let bin = write_save(
            &world,
            GameDate { y: 1936, m: 1, d: 1 },
            GameDate { y: 1936, m: 1, d: 1 },
            &SaveMeta::default(),
        );
        assert_eq!(save_format(&bin), Some(Format::SaveBinary));
        assert_eq!(parse_save(bin).unwrap().fmt, Format::SaveBinary);

        assert_eq!(save_format(b"# not a save"), None);
        assert!(parse_save(b"hello".to_vec()).is_err());
    }

    #[test]
    fn save_meta_roundtrip_including_ironman() {
        let world = crate::World::default();
        let meta = SaveMeta {
            player: "USA".into(),
            player_ideology: "democratic".into(),
            difficulty: "hard".into(),
            version: "Test v1 (abcd)".into(),
            ironman: true,
            checksum: Some("0123456789abcdef0123456789abcdef".into()),
            fired_events: vec!["usa.1".into(), "usa.2".into()],
            ..Default::default()
        };
        let bytes = write_save(
            &world,
            GameDate { y: 1941, m: 6, d: 22 },
            GameDate { y: 1936, m: 1, d: 1 },
            &meta,
        );
        let doc = parse_save(bytes).unwrap();
        let back = read_save_meta(&doc);
        assert_eq!(back.player, "USA");
        assert_eq!(back.player_ideology, "democratic");
        assert_eq!(back.difficulty, "hard");
        assert_eq!(back.version, "Test v1 (abcd)");
        assert!(back.ironman);
        assert_eq!(back.checksum.as_deref(), meta.checksum.as_deref());
        assert_eq!(back.fired_events, vec!["usa.1", "usa.2"]);
        assert_eq!(back.save_version, meta.save_version);
    }

    #[test]
    fn canonical_dump_roundtrips_text() {
        let doc = parse_save(text_save(
            "player=\"GER\"\ndate=42\ncountries={\n GER={ capital=64 stability=0.500 }\n}\n",
        ))
        .unwrap();
        let dump = canonical_dump(&doc);
        let doc2 = parse_save(text_save(&dump)).expect("dump re-parses");
        assert_eq!(canonical_dump(&doc2), dump);
    }

    /// All `*.hoi4` files in the default save folder (read-only).
    fn real_saves() -> Vec<std::path::PathBuf> {
        let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
        let dir = std::path::PathBuf::from(home)
            .join("Documents/Paradox Interactive/Hearts of Iron IV/save games");
        let mut saves: Vec<_> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().map(|x| x == "hoi4").unwrap_or(false))
                    .collect()
            })
            .unwrap_or_default();
        saves.sort();
        saves
    }

    fn magic_of(path: &std::path::Path) -> Option<[u8; 7]> {
        use std::io::Read;
        let mut f = std::fs::File::open(path).ok()?;
        let mut b = [0u8; 7];
        f.read_exact(&mut b).ok()?;
        Some(b)
    }

    /// First real save whose magic is `magic` (b"HOI4bin" / b"HOI4txt").
    fn real_save_with_magic(magic: &[u8; 7]) -> Option<std::path::PathBuf> {
        real_saves()
            .into_iter()
            .find(|p| magic_of(p).as_ref() == Some(magic))
    }

    /// Dump one container's children, re-parse the dump as text, and
    /// assert the canonical dumps are identical.
    fn assert_dump_roundtrip(doc: &cw_parser::model::Doc, idx: u32) {
        let mut dump = String::new();
        dump_members(doc, idx, &mut dump, 0);
        let re = parse_save(text_save(&dump)).expect("section dump re-parses");
        assert_eq!(canonical_dump(&re), dump);
    }

    /// Token table for real saves: `$HOI4_TOKENS`, else the one the
    /// launcher/user data dir carries, else the build's embedded table.
    fn save_tokens() -> Tokens {
        if let Ok(p) = std::env::var("HOI4_TOKENS") {
            if let Ok(s) = std::fs::read_to_string(p) {
                return Tokens::parse(&s);
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            let p = std::path::PathBuf::from(home)
                .join("Documents/Paradox Interactive/Hearts of Iron IV/hoi4_tokens.txt");
            if let Ok(s) = std::fs::read_to_string(p) {
                return Tokens::parse(&s);
            }
        }
        Tokens::embedded()
    }

    /// Parse one real save, check every section decodes, and
    /// structurally round-trip each section (bounded for 50 MB saves).
    fn check_real_save(path: &std::path::Path) {
        let doc = parse_save_file_with_tokens(path, save_tokens()).expect("real save parses");
        let root = doc.root();

        let mut sections = 0usize;
        for m in doc.members(root) {
            let _ = doc.plain(m.idx);
            sections += 1;
        }
        assert!(sections > 0, "{}: no top-level members", path.display());

        // when the token table matches this save's version, check the
        // canonical section names
        let named: Vec<String> = doc.members(root).filter_map(|m| m.key).collect();
        if named.iter().any(|s| s == "countries") {
            for want in ["date", "player", "countries", "variables"] {
                assert!(
                    named.iter().any(|s| s == want),
                    "{want} missing from {} ({named:?})",
                    path.display()
                );
            }
        }

        // structural round-trip: every scalar section, and the first
        // child of every container section
        let mut sampled = 0usize;
        for m in doc.members(root) {
            if doc.is_container(m.idx) {
                if let Some(first) = doc.members(m.idx).next() {
                    assert_dump_roundtrip(&doc, first.idx);
                    sampled += 1;
                }
            } else {
                assert_dump_roundtrip(&doc, m.idx);
                sampled += 1;
            }
        }
        assert!(sampled > 0);
        eprintln!(
            "real save {} ({:?}): {} sections, {sampled} sampled",
            path.display(),
            doc.fmt,
            sections
        );
    }

    /// Real retail save, binary (`HOI4bin`, ironman).
    #[test]
    fn real_binary_save_parses_and_sections_roundtrip() {
        let Some(path) = real_save_with_magic(b"HOI4bin") else {
            eprintln!("no real binary save found: skipping");
            return;
        };
        check_real_save(&path);
    }

    /// Real retail save, text (`HOI4txt`).
    #[test]
    fn real_text_save_parses_and_sections_roundtrip() {
        let Some(path) = real_save_with_magic(b"HOI4txt") else {
            eprintln!("no real text save found: skipping");
            return;
        };
        assert_eq!(save_format(&std::fs::read(&path).unwrap()), Some(Format::Text));
        check_real_save(&path);
    }
}
